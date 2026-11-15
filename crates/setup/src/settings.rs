//! The setup service's settings: the only place in this crate that reads environment variables
//! (NATS and telemetry read theirs in `coworker_core`).

use coworker_core::env::{Platform, var};

pub struct Settings {
    /// NATS, logs and traces.
    pub platform: Platform,
    pub mattermost_url: String,
    /// The platform's Mattermost admin token (ADR 0003: only setup holds it).
    pub mattermost_token: String,
    /// (URL, admin token) for Gitea; None leaves code out of the scope choices.
    pub gitea: Option<(String, String)>,
    /// (URL, admin API key) for Redmine; None leaves projects out of the scope choices.
    pub redmine: Option<(String, String)>,
    /// Tokens Mattermost sends with `/kraki` (one per team the command is registered in).
    pub slash_tokens: Vec<String>,
    /// Signs dialog state and button context; None: a random key per start.
    pub state_key: Option<Vec<u8>>,
    /// How Mattermost reaches this service, e.g. http://setup:8080.
    pub url: String,
    pub listen_addr: String,
}

impl Settings {
    pub fn from_env() -> anyhow::Result<Self> {
        Ok(Settings {
            platform: Platform::read("coworker-setup")?,
            mattermost_url: var("MATTERMOST_URL").unwrap_or_else(|| "http://mattermost:8065".into()),
            mattermost_token: var("MATTERMOST_TOKEN").ok_or_else(|| anyhow::anyhow!("MATTERMOST_TOKEN is required (cargo xtask bootstrap)"))?,
            gitea: credentials("GITEA_URL", "http://gitea:3000", "GITEA_TOKEN"),
            redmine: credentials("REDMINE_URL", "http://redmine:3000", "REDMINE_API_KEY"),
            slash_tokens: var("SETUP_SLASH_TOKENS").unwrap_or_default().split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect(),
            state_key: var("SETUP_STATE_KEY").map(String::into_bytes),
            url: var("SETUP_URL").unwrap_or_else(|| "http://setup:8080".into()).trim_end_matches('/').to_string(),
            listen_addr: var("LISTEN_ADDR").unwrap_or_else(|| "0.0.0.0:8080".into()),
        })
    }
}

/// (URL, secret) when the secret is set.
fn credentials(url: &str, default: &str, secret: &str) -> Option<(String, String)> {
    var(secret).map(|s| (var(url).unwrap_or_else(|| default.into()), s))
}
