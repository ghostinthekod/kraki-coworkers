//! The auditor's settings: the only place in this crate that reads environment variables (NATS
//! and telemetry read theirs in `coworker_core`).

use coworker_core::env::{Platform, required, url, var};

pub struct Settings {
    /// NATS, logs and traces.
    pub platform: Platform,
    pub writer_url: String,
    pub reader_url: String,
    /// Admin accounts for the alerts page (`user:salt:hash,...`).
    pub admins: String,
    /// The private platform-admin channel (cargo xtask bootstrap).
    pub alerts_channel: Option<String>,
    /// Where admins open the page, e.g. http://localhost:8096.
    pub public_url: String,
    /// Langfuse project URL for trace links.
    pub langfuse: String,
    /// The least refusals in 15 minutes that can be a spike.
    pub spike_min: i64,
    pub listen_addr: String,
}

impl Settings {
    pub fn from_env() -> anyhow::Result<Self> {
        Ok(Settings {
            platform: Platform::read("coworker-auditor")?,
            writer_url: required("AUDIT_WRITER_URL")?,
            reader_url: required("AUDIT_READER_URL")?,
            admins: var("AUDITOR_ADMINS").unwrap_or_default(),
            alerts_channel: var("ALERTS_CHANNEL_ID"),
            public_url: url("AUDITOR_PUBLIC_URL", "http://localhost:8096"),
            langfuse: url("LANGFUSE_PROJECT_URL", "http://localhost:3100/project/foo-coworkers"),
            spike_min: var("SPIKE_MIN").and_then(|v| v.parse().ok()).unwrap_or(20),
            listen_addr: var("LISTEN_ADDR").unwrap_or_else(|| "0.0.0.0:8080".into()),
        })
    }
}
