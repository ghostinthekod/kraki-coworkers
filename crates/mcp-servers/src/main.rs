//! MCP servers for Foo's systems (ADR 0001). One binary; `SYSTEM` picks which system this process
//! serves, and each process gets only that system's credentials, so a compromised server exposes
//! one system, not four.
//!
//!   SYSTEM=gitea       GITEA_URL, GITEA_TOKEN          reads as the requester (`Sudo:`)
//!   SYSTEM=redmine     REDMINE_URL, REDMINE_API_KEY    reads as the requester (`X-Redmine-Switch-User:`)
//!   SYSTEM=bookstack   BOOKSTACK_URL, BOOKSTACK_TOKEN_ID/SECRET   team-scoped reader (no impersonation)
//!   SYSTEM=mattermost  MATTERMOST_URL, MATTERMOST_TOKEN  reads after checking the requester's membership
//!
//! Every request carries the run token (`Authorization: Bearer`), verified with RUN_TOKEN_KEY.
//! Every server drops off-limits resources from its results (ADR 0006, layer 5) and returns
//! source records with dates (ADR 0005).

mod args;
mod bookstack;
mod endpoint;
mod gitea;
mod http;
mod mattermost;
mod redmine;
mod settings;
mod text;

use coworker_core::mcp::{ToolDef, ToolResult};
use coworker_core::token::{RunClaims, TokenKey};
use serde_json::Value;
use settings::{Settings, SystemSettings};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// A tool's answer. `Err` is an early refusal or invalid call, so tools can use `?`; both
/// sides go back to the caller the same way.
pub type Reply = Result<ToolResult, ToolResult>;
pub type ToolFuture<'a> = Pin<Box<dyn Future<Output = Reply> + Send + 'a>>;

/// One system's tools.
pub trait System: Send + Sync {
    fn name(&self) -> &'static str;
    fn tools(&self) -> Vec<ToolDef>;
    fn call<'a>(&'a self, claims: &'a RunClaims, tool: &'a str, args: Value) -> ToolFuture<'a>;
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let settings = Settings::from_env()?;
    let telemetry = coworker_core::telemetry::init(&settings.platform.telemetry)?;
    let system = system(settings.system);
    let app = endpoint::router(endpoint::AppState { system: system.clone(), key: TokenKey::from_secret(settings.run_token_key)? });
    let listener = tokio::net::TcpListener::bind(&settings.listen_addr).await?;
    tracing::info!(addr = %settings.listen_addr, system = system.name(), "MCP server listening");
    axum::serve(listener, app).await?;
    if let Some(p) = telemetry {
        let _ = p.shutdown();
    }
    Ok(())
}

fn system(settings: SystemSettings) -> Arc<dyn System> {
    match settings {
        SystemSettings::Gitea(c) => Arc::new(gitea::Gitea::new(c)),
        SystemSettings::Redmine(c) => Arc::new(redmine::Redmine::new(c)),
        SystemSettings::BookStack(c) => Arc::new(bookstack::BookStack::new(c)),
        SystemSettings::Mattermost(c) => Arc::new(mattermost::Mattermost::new(c)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_advertised_tool_has_a_progress_label() {
        // Placeholder credentials: building a server makes no request.
        let (url, secret) = (|| "http://test".to_string(), || "test".to_string());
        let systems = [
            SystemSettings::BookStack(bookstack::Config { url: url(), public_url: url(), token_id: secret(), token_secret: secret() }),
            SystemSettings::Gitea(gitea::Config { url: url(), public_url: url(), token: secret() }),
            SystemSettings::Mattermost(mattermost::Config { url: url(), public_url: url(), token: secret() }),
            SystemSettings::Redmine(redmine::Config { url: url(), public_url: url(), api_key: secret() }),
        ];
        let missing: Vec<String> = systems.into_iter().map(system).flat_map(|s| s.tools()).map(|t| t.name).filter(|n| !coworker_core::progress::has_label(n)).collect();
        assert!(missing.is_empty(), "tools with no progress label in coworker_core::progress: {missing:?}");
    }
}
