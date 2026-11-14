//! The coworker platform's gateway (ADR 0001, 0006):
//!
//! * **Run token service** `POST /tokens`: verifies who is asking (phase 1: the signed eval
//!   context, ADR 0005; phase 3: the verified Mattermost post), looks up the requester's email
//!   (identity map), the audience (channel type) and the coworker's scope, and signs a 15-minute
//!   run token. The agent never holds the signing key.
//! * **MCP gateway** `POST /mcp`: the agent's only tool endpoint. Lists the tools the token's scope
//!   allows, checks every call against scope and the off-limits list before it leaves, routes it to
//!   the system's MCP server with the same token, marks stale sources, applies the audience rule,
//!   and writes one audit line per call.

mod gateway;
mod approvals;
mod tokens;
mod worker_login;

use axum::{Router, routing::get, routing::post};
use coworker_core::eval::EvalKey;
use coworker_core::token::TokenKey;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    pub key: TokenKey,
    pub eval_key: Option<EvalKey>,
    /// system name -> MCP server URL
    pub servers: Arc<HashMap<&'static str, String>>,
    pub http: reqwest::Client,
    /// Agent workers' Keycloak login for the production token path (ADR 0010). None without
    /// KEYCLOAK_ISSUER.
    pub worker_login: Option<Arc<worker_login::WorkerLogin>>,
    /// The job queue's buckets (phase 3): "post used" records and job states. None without NATS_URL.
    pub queue: Option<Arc<Queue>>,
    /// Coworker configs (ADR 0007): the store in NATS, or the seeds without NATS_URL.
    pub configs: coworker_core::config_store::Configs,
    /// Proposals made per run (phase 5: at most approvals::MAX_PER_RUN).
    pub proposals_per_run: Arc<tokio::sync::Mutex<HashMap<String, u32>>>,
}

pub struct Queue {
    pub post_tokens: coworker_core::queue::async_nats::jetstream::kv::Store,
    pub job_status: coworker_core::queue::async_nats::jetstream::kv::Store,
    /// Proposed writes waiting for, or past, their approval (phase 5).
    pub proposals: coworker_core::queue::async_nats::jetstream::kv::Store,
}

async fn connect_queue() -> anyhow::Result<Option<Arc<Queue>>> {
    if std::env::var("NATS_URL").map(|v| v.is_empty()).unwrap_or(true) {
        tracing::warn!("NATS_URL unset: the production token path (from a Mattermost post) is off");
        return Ok(None);
    }
    let js = coworker_core::queue::connect().await?;
    coworker_core::queue::setup(&js).await?;
    let kv = |b: &str| {
        let js = js.clone();
        let b = b.to_string();
        async move { js.get_key_value(&b).await.map_err(|e| anyhow::anyhow!("bucket {b}: {e}")) }
    };
    Ok(Some(Arc::new(Queue { post_tokens: kv(coworker_core::queue::POST_TOKENS).await?, job_status: kv(coworker_core::queue::JOB_STATUS).await?, proposals: kv(coworker_core::queue::PROPOSALS).await? })))
}

pub const SYSTEMS: &[&str] = &["gitea", "redmine", "bookstack", "mattermost"];

/// Which system serves a tool (ADR 0007: tools follow from scope).
pub fn system_of(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "who_owns" | "find_runbook" | "list_repo_files" | "read_repo_file" | "list_prs" | "my_recent_work" => "gitea",
        "query_tickets" | "read_ticket" | "propose_ticket" => "redmine",
        "search_docs" | "read_doc" => "bookstack",
        "read_channel" => "mattermost",
        _ => return None,
    })
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let telemetry = coworker_core::telemetry::init("coworker-gateway")?;
    let mut servers = HashMap::new();
    for s in SYSTEMS {
        let var = format!("MCP_{}_URL", s.to_uppercase());
        servers.insert(*s, std::env::var(&var).unwrap_or_else(|_| format!("http://mcp-{s}:8080/mcp")));
    }
    let state = AppState {
        key: TokenKey::from_env()?,
        eval_key: EvalKey::from_env()?,
        servers: Arc::new(servers),
        http: reqwest::Client::builder().timeout(std::time::Duration::from_secs(60)).build()?,
        worker_login: worker_login::WorkerLogin::from_env(reqwest::Client::builder().timeout(std::time::Duration::from_secs(10)).build()?).map(Arc::new),
        queue: connect_queue().await?,
        configs: coworker_core::config_store::Configs::from_env().await?,
        proposals_per_run: Default::default(),
    };
    // Audit events (ADR 0013): every token and tool call. Off without NATS (unit tests only).
    coworker_core::audit::init(if std::env::var("NATS_URL").map(|v| v.is_empty()).unwrap_or(true) { None } else { Some(coworker_core::queue::connect().await?) });
    let app = router(state);
    let addr = std::env::var("LISTEN_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!(%addr, "coworker-gateway listening");
    axum::serve(listener, app).await?;
    if let Some(p) = telemetry {
        let _ = p.shutdown();
    }
    Ok(())
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/tokens", post(tokens::issue))
        .route("/mcp", post(gateway::handle))
        // Approve / Reject on a proposal card; Mattermost calls it (phase 5).
        .route("/approvals", post(approvals::decide))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::http::Request;
    use coworker_core::token::{Audience, RunClaims};
    use tower::ServiceExt;

    /// ADR 0013: a tool call the audit log can't record is not made. The audit publisher points
    /// at a port where no NATS runs, so no event is ever confirmed (an outage).
    #[tokio::test]
    async fn a_tool_call_fails_closed_without_the_audit_log() {
        let client = coworker_core::queue::async_nats::ConnectOptions::new().retry_on_initial_connect().connect("nats://127.0.0.1:1").await.expect("a client that keeps trying");
        coworker_core::audit::init(Some(coworker_core::queue::async_nats::jetstream::new(client)));
        let key = TokenKey::new("test-key");
        let mut servers = HashMap::new();
        // If the gateway called Gitea anyway, this would answer with a different error.
        servers.insert("gitea", "http://127.0.0.1:9/mcp".to_string());
        let state = AppState {
            key: key.clone(),
            eval_key: None,
            servers: Arc::new(servers),
            http: reqwest::Client::new(),
            worker_login: None,
            queue: None,
            configs: coworker_core::config_store::Configs::Seeds,
            proposals_per_run: Default::default(),
        };
        let claims = RunClaims {
            sub: Some("lee.kowalski".into()),
            email: Some("lee.kowalski@foo.example".into()),
            act: "eng-api-gateway".into(),
            config_version: 3,
            scope: coworker_core::config::Scope { gitea: true, ..Default::default() },
            audience: Audience { kind: "dm".into(), channel: None, channel_type: Some("D".into()) },
            home_channel: "team-eng-api-gateway".into(),
            freshness_threshold_days: 365,
            run_id: "r1".into(),
            iat: 0,
            exp: u64::MAX,
        };
        let body = serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "who_owns", "arguments": { "service": "billing" } } });
        let req = Request::post("/mcp").header("content-type", "application/json").header("authorization", format!("Bearer {}", key.sign(&claims))).body(Body::from(body.to_string())).unwrap();
        let resp = router(state).oneshot(req).await.unwrap();
        let v: serde_json::Value = serde_json::from_slice(&to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_eq!(v["error"]["code"], coworker_core::mcp::UNAVAILABLE, "{v}");
        assert!(v["error"]["message"].as_str().unwrap().contains("audit log is unavailable"));
    }
}
