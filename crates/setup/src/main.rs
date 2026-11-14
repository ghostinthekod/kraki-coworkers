//! coworker-setup (ADR 0002, 0004, docs/tickets/P4-02): teams create and manage their coworkers
//! in Mattermost, without a plugin (ADR 0003).
//!
//!   POST /slash    the `/kraki` slash command (registered by `cargo xtask bootstrap`)
//!   POST /dialog   submitted dialogs (create, edit, scope)
//!   POST /action   setup-card buttons
//!
//! Holds the Mattermost admin token (to create and retire bots, ADR 0003) and, for the scope
//! dropdowns, the Gitea and Redmine admin credentials to look up what the *editor* can access
//! (ADR 0002). Writes coworker configs as new versions (ADR 0007, 0015) and bot tokens to the
//! bot-tokens bucket, where only the connector reads them.

mod access;
mod commands;
mod mm;
mod signed;

use axum::{Form, Json, Router, extract::State, routing::get, routing::post};
use coworker_core::config_store::Configs;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

pub struct App {
    mm: mm::Mattermost,
    systems: access::Systems,
    configs: Configs,
    js: coworker_core::queue::async_nats::jetstream::Context,
    /// Tokens Mattermost sends with `/kraki` (one per team the command is registered in).
    slash_tokens: Vec<String>,
    /// Signs dialog state and button context.
    key: Vec<u8>,
    /// How Mattermost reaches this service, e.g. http://setup:8080.
    url: String,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let telemetry = coworker_core::telemetry::init("coworker-setup")?;
    let need = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty()).ok_or_else(|| anyhow::anyhow!("{k} is required (cargo xtask bootstrap)"));
    let mm = mm::Mattermost::new(&std::env::var("MATTERMOST_URL").unwrap_or_else(|_| "http://mattermost:8065".into()), &need("MATTERMOST_TOKEN")?);
    let js = coworker_core::queue::connect().await?;
    let configs = Configs::open(&js).await?;
    coworker_core::audit::init(Some(js.clone()));
    let slash_tokens: Vec<String> = std::env::var("SETUP_SLASH_TOKENS").unwrap_or_default().split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
    if slash_tokens.is_empty() {
        tracing::warn!("SETUP_SLASH_TOKENS is empty: /kraki is refused until `cargo xtask bootstrap` registers it");
    }
    let key = std::env::var("SETUP_STATE_KEY").ok().filter(|k| !k.is_empty()).map(String::into_bytes).unwrap_or_else(|| {
        tracing::warn!("SETUP_STATE_KEY unset: a random key; open dialogs and card buttons stop working on restart");
        uuid::Uuid::new_v4().as_bytes().to_vec()
    });
    let app = Arc::new(App {
        mm,
        systems: access::Systems::from_env(),
        configs,
        js,
        slash_tokens,
        key,
        url: std::env::var("SETUP_URL").unwrap_or_else(|_| "http://setup:8080".into()).trim_end_matches('/').to_string(),
    });
    let router = Router::new()
        .route("/slash", post(slash))
        .route("/dialog", post(dialog))
        .route("/action", post(action))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(app);
    let addr = std::env::var("LISTEN_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!(%addr, "coworker-setup listening");
    axum::serve(listener, router).await?;
    if let Some(p) = telemetry {
        let _ = p.shutdown();
    }
    Ok(())
}

async fn slash(State(app): State<Arc<App>>, Form(form): Form<HashMap<String, String>>) -> Json<Value> {
    Json(commands::slash(&app, &form).await)
}

async fn dialog(State(app): State<Arc<App>>, Json(body): Json<Value>) -> Json<Value> {
    Json(commands::dialog(&app, &body).await)
}

async fn action(State(app): State<Arc<App>>, Json(body): Json<Value>) -> Json<Value> {
    Json(commands::action(&app, &body).await)
}
