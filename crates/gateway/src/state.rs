//! What every request handler shares.

use crate::settings::Settings;
use crate::worker_login::WorkerLogin;
use coworker_core::config_store::Configs;
use coworker_core::eval::EvalKey;
use coworker_core::queue::{self, async_nats::jetstream::{self, kv::Store}};
use coworker_core::token::TokenKey;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone)]
pub struct AppState {
    pub key: TokenKey,
    pub eval_key: Option<EvalKey>,
    /// system name -> MCP server URL
    pub servers: Arc<HashMap<&'static str, String>>,
    pub http: reqwest::Client,
    /// Agent workers' Keycloak login for the production token path (ADR 0010). None without
    /// KEYCLOAK_ISSUER.
    pub worker_login: Option<Arc<WorkerLogin>>,
    /// The job queue's buckets (phase 3): "post used" records and job states. None without NATS_URL.
    pub queue: Option<Arc<Queue>>,
    /// Coworker configs (ADR 0007): the store in NATS, or the seeds without NATS_URL.
    pub configs: Configs,
    /// Proposals made per run (phase 5: at most approvals::MAX_PER_RUN).
    pub proposals_per_run: Arc<tokio::sync::Mutex<HashMap<String, u32>>>,
    /// Thread context budget for the production token path (ADR 0011).
    pub thread_budget_tokens: usize,
}

pub struct Queue {
    pub post_tokens: Store,
    pub job_status: Store,
    /// Proposed writes waiting for, or past, their approval (phase 5).
    pub proposals: Store,
}

impl AppState {
    pub async fn new(settings: Settings, js: Option<jetstream::Context>) -> anyhow::Result<Self> {
        let worker_login = settings.keycloak_issuer.map(|issuer| {
            let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().unwrap_or_default();
            Arc::new(WorkerLogin::new(http, issuer, settings.token_clients))
        });
        Ok(AppState {
            key: TokenKey::from_secret(settings.run_token_key)?,
            eval_key: EvalKey::from_settings(settings.eval_context_key, &settings.platform_env)?,
            servers: Arc::new(settings.servers),
            http: reqwest::Client::builder().timeout(Duration::from_secs(60)).build()?,
            worker_login,
            queue: match &js {
                Some(js) => Some(Arc::new(Queue::open(js, settings.platform.max_runs_in_flight).await?)),
                None => None,
            },
            configs: Configs::open_or_seeds(js.as_ref()).await?,
            proposals_per_run: Default::default(),
            thread_budget_tokens: settings.thread_budget_tokens,
        })
    }
}

impl Queue {
    async fn open(js: &jetstream::Context, max_runs_in_flight: i64) -> anyhow::Result<Self> {
        queue::setup(js, max_runs_in_flight).await?;
        Ok(Queue { post_tokens: queue::bucket(js, queue::POST_TOKENS).await?, job_status: queue::bucket(js, queue::JOB_STATUS).await?, proposals: queue::bucket(js, queue::PROPOSALS).await? })
    }
}
