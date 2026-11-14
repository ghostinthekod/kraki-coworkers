//! Who a run is for. In production this comes from the run token (ADR 0001); in evals from the
//! signed eval context (ADR 0005, `eval.rs`). Tools receive it and pass it on to the gateway.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RunContext {
    /// Coworker config id, e.g. `eng-api-gateway`.
    pub coworker: String,
    /// Mattermost username of the person asking; `None` for scheduled runs (ADR 0004).
    #[serde(default)]
    pub requester: Option<String>,
    /// Mattermost channel name (or `dm`) the reply goes to; it defines the audience.
    #[serde(default)]
    pub channel: Option<String>,
    /// Evals only (ADR 0007): run against this stored config version instead of the current one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_version: Option<u32>,
}

impl RunContext {
    /// A run with no requester or channel (used by tests and the plain chat endpoint).
    pub fn anonymous(coworker: &str) -> Self {
        RunContext { coworker: coworker.into(), requester: None, channel: None, config_version: None }
    }
}
