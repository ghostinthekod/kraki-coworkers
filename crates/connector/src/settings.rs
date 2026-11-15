//! The connector's settings: the only place that reads environment variables.

use coworker_core::env::{Platform, var};

pub(crate) struct Settings {
    /// NATS, logs and traces.
    pub platform: Platform,
    /// Mattermost base URL, e.g. http://mattermost:8065
    pub mattermost_url: String,
    /// The alerts bot (ADR 0013); without it, alerts are on the auditor's page only.
    pub alerts_bot_token: Option<String>,
    /// Where approval cards' buttons send their clicks (the gateway).
    pub approvals_url: String,
}

impl Settings {
    pub fn from_env() -> anyhow::Result<Self> {
        Ok(Settings {
            platform: Platform::read("coworker-connector")?,
            mattermost_url: var("MATTERMOST_URL").unwrap_or_else(|| "http://mattermost:8065".into()).trim_end_matches('/').to_string(),
            alerts_bot_token: var("ALERTS_BOT_TOKEN"),
            approvals_url: var("APPROVALS_URL").unwrap_or_else(|| "http://gateway:8080/approvals".into()),
        })
    }
}

/// A coworker's bot token from `BOT_TOKEN_<COWORKER>` (bootstrap's bots, in .env).
pub(crate) fn bot_token(coworker: &str) -> Option<String> {
    var(&format!("BOT_TOKEN_{}", coworker.to_uppercase().replace('-', "_")))
}
