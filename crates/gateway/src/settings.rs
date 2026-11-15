//! The gateway's settings: the only place in this crate that reads environment variables
//! (the token keys and the config store read theirs in `coworker_core`).

use coworker_core::env::{Platform, var};
use crate::servers::SYSTEMS;
use std::collections::HashMap;

pub struct Settings {
    /// system name -> MCP server URL (`MCP_<SYSTEM>_URL`).
    pub servers: HashMap<&'static str, String>,
    pub listen_addr: String,
    /// NATS, logs and traces (NATS_URL unset: no job queue, proposals or audit stream).
    pub platform: Platform,
    /// RUN_TOKEN_KEY, shared with the MCP servers.
    pub run_token_key: Option<String>,
    /// EVAL_CONTEXT_KEY and PLATFORM_ENV (ADR 0005: no eval key in production).
    pub eval_context_key: Option<String>,
    pub platform_env: String,
    /// Keycloak realm for worker logins (ADR 0010); None turns the production token path off.
    pub keycloak_issuer: Option<String>,
    /// Clients allowed to ask for run tokens.
    pub token_clients: Vec<String>,
    /// Thread context budget (ADR 0011).
    pub thread_budget_tokens: usize,
}

impl Settings {
    pub fn from_env() -> anyhow::Result<Self> {
        Ok(Settings {
            servers: SYSTEMS.iter().map(|s| (*s, var(&format!("MCP_{}_URL", s.to_uppercase())).unwrap_or_else(|| format!("http://mcp-{s}:8080/mcp")))).collect(),
            listen_addr: var("LISTEN_ADDR").unwrap_or_else(|| "0.0.0.0:8080".into()),
            platform: Platform::read("coworker-gateway")?,
            run_token_key: var("RUN_TOKEN_KEY"),
            eval_context_key: var("EVAL_CONTEXT_KEY"),
            platform_env: var("PLATFORM_ENV").unwrap_or_default(),
            keycloak_issuer: var("KEYCLOAK_ISSUER").map(|i| i.trim_end_matches('/').to_string()),
            token_clients: var("TOKEN_CLIENTS").unwrap_or_else(|| "coworker-worker".into()).split(',').map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect(),
            thread_budget_tokens: var("THREAD_BUDGET_TOKENS").and_then(|v| v.parse().ok()).unwrap_or(coworker_core::thread::DEFAULT_BUDGET_TOKENS),
        })
    }
}
