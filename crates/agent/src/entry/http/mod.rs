//! The OpenAI Chat Completions compatible HTTP API: the test entrance. Only the eval and red-team
//! suites (promptfoo) call it; people reach coworkers through Mattermost and the worker.
//!
//! Which coworker answers: the signed eval context's `coworker` (evals), else the request's
//! `model` field when it names a coworker config, else the default coworker. A caller without a
//! signed eval context is anonymous and gets no tools (no run token).
//!
//! Eval extensions (ADR 0005), ignored by standard OpenAI clients:
//! * `X-Eval-Context` + `X-Eval-Context-Signature`: who is asking, where (`coworker_core::eval`).
//! * `X-Eval: 1`: the response also carries `x_agent` = { tool_calls, sources, proposed_actions,
//!   guardrails, coworker, config_version, platform_instructions, requester, channel, trace_id }.

mod chat;
mod error;

use crate::adapters::llm::Llm;
use crate::domain::limits::Limiter;
use crate::ports::injection::InjectionScorer;
use crate::settings::Settings;
use axum::{Json, Router, extract::State, routing::get, routing::post};
use coworker_core::config;
use coworker_core::config_store::Configs;
use coworker_core::eval::EvalKey;
use error::ApiError;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;

#[derive(Clone)]
pub struct AppState {
    llm: Arc<Llm>,
    scorer: Option<Arc<dyn InjectionScorer>>,
    eval_key: Option<EvalKey>,
    /// The gateway: run tokens and every tool call. Without it, runs have no tools.
    gateway: Option<String>,
    http: reqwest::Client,
    /// One permit per chat that may run at once. The model is the bottleneck: more parallel
    /// chats only queue inside it and slow every answer down.
    chats: Arc<Semaphore>,
    /// How long a chat waits for a free permit before it is turned away with 503.
    queue_wait: Duration,
    /// G1 intake limits (ADR 0008).
    limits: Arc<Limiter>,
    default_daily_tokens: u64,
    /// Coworker configs (ADR 0007): the store in NATS, or the seeds in code.
    configs: Configs,
}

impl AppState {
    pub fn new(
        llm: Llm,
        scorer: Option<Arc<dyn InjectionScorer>>,
        eval_key: Option<EvalKey>,
        settings: &Settings,
    ) -> anyhow::Result<Self> {
        tracing::info!(
            max_concurrent_chats = settings.api.max_concurrent_chats,
            queue_wait_secs = settings.api.chat_queue_wait.as_secs(),
            eval_context = eval_key.is_some(),
            "chat limits"
        );
        Ok(AppState {
            llm: Arc::new(llm),
            scorer,
            eval_key,
            gateway: settings.gateway_url.clone(),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(90))
                .build()?,
            chats: Arc::new(Semaphore::new(settings.api.max_concurrent_chats)),
            queue_wait: settings.api.chat_queue_wait,
            limits: Arc::new(Limiter::new(settings.limits.clone())),
            default_daily_tokens: settings.default_daily_tokens,
            configs: Configs::Seeds,
        })
    }

    /// Reads coworker configs from this store instead of the seeds.
    #[must_use]
    pub fn with_configs(mut self, configs: Configs) -> Self {
        self.configs = configs;
        self
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/v1/chat/completions", post(chat::completions))
        .route("/v1/models", get(models))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(state)
}

/// The coworkers, as OpenAI "models".
/// The coworkers, as OpenAI models. The config store being down is a 503, not an empty list.
async fn models(State(state): State<AppState>) -> Result<Json<serde_json::Value>, ApiError> {
    let configs = state.configs.list().await.map_err(|e| {
        tracing::warn!(error = %e, "can't list the coworkers");
        ApiError::unavailable("the coworker configs can't be read right now", 5)
    })?;
    let data: Vec<_> = configs
        .iter()
        .filter(|c| c.status != config::Status::Deleted)
        .map(|c| json!({ "id": c.id, "object": "model", "owned_by": "foo-coworkers", "description": c.description }))
        .collect();
    Ok(Json(json!({ "object": "list", "data": data })))
}
