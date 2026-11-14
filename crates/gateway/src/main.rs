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
mod tokens;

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
}

pub const SYSTEMS: &[&str] = &["gitea", "redmine", "bookstack", "mattermost"];

/// Which system serves a tool (ADR 0007: tools follow from scope).
pub fn system_of(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "who_owns" | "find_runbook" | "list_repo_files" | "read_repo_file" | "list_prs" => "gitea",
        "query_tickets" | "read_ticket" => "redmine",
        "search_docs" | "read_doc" => "bookstack",
        "read_channel" => "mattermost",
        _ => return None,
    })
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .json()
        .init();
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
    };
    let app = router(state);
    let addr = std::env::var("LISTEN_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!(%addr, "coworker-gateway listening");
    axum::serve(listener, app).await?;
    Ok(())
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/tokens", post(tokens::issue))
        .route("/mcp", post(gateway::handle))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(state)
}
