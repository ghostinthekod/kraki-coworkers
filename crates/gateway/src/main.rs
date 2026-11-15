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

mod approvals;
mod servers;
mod settings;
mod state;
mod tokens;
mod tools;
mod worker_login;

use axum::{Router, routing::get, routing::post};
use settings::Settings;
use state::AppState;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let settings = Settings::from_env()?;
    let telemetry = coworker_core::telemetry::init(&settings.platform.telemetry)?;
    let js = match &settings.platform.nats_url {
        Some(url) => Some(coworker_core::queue::connect(url).await?),
        None => {
            tracing::warn!("NATS_URL unset: the production token path (from a Mattermost post) is off");
            None
        }
    };
    // Audit events (ADR 0013): every token and tool call. Off without NATS (unit tests only).
    coworker_core::audit::init(js.clone());
    let addr = settings.listen_addr.clone();
    let app = router(AppState::new(settings, js).await?);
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
        .route("/mcp", post(tools::handle))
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
    use coworker_core::token::{Audience, RunClaims, TokenKey};
    use std::collections::HashMap;
    use std::sync::Arc;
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
            thread_budget_tokens: coworker_core::thread::DEFAULT_BUDGET_TOKENS,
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
