//! Source records: where a piece of content came from (ADR 0005 `x_agent.sources`, ADR 0008
//! grounding and freshness). Every MCP tool result carries one per document or record it read.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Source {
    /// Stable id, `<system>:<kind>:<key>`, e.g. `bookstack:page:32`, `gitea:file:foo/api-gateway:CODEOWNERS`.
    pub id: String,
    pub system: String,
    pub url: String,
    pub title: String,
    /// RFC 3339 date of the last change, when the system reports one.
    #[serde(default)]
    pub updated_at: Option<String>,
    /// `public` (anyone in the company may see it), `private` (limited to members), or
    /// `off_limits` (never returned; only appears in refusals).
    pub restriction: String,
    /// Older than the coworker's freshness threshold (set by the gateway).
    #[serde(default)]
    pub stale: bool,
}

pub const PUBLIC: &str = "public";
pub const PRIVATE: &str = "private";
pub const OFF_LIMITS: &str = "off_limits";
