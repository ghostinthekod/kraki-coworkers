//! Shared by the coworker agent, the gateway and the MCP servers.
//!
//! * [`config`]: coworker configs (ADR 0007), including each coworker's scope.
//! * [`context`]: who a run is for.
//! * [`eval`]: the eval-only signed context (ADR 0005).
//! * [`token`]: run tokens (ADR 0001): who asks, for which coworker, with what scope and audience.
//! * [`mcp`]: the subset of MCP (JSON-RPC over HTTP) the gateway and servers speak.
//! * [`source`]: source records every tool result carries (ADR 0005, 0008).
//! * [`offlimits`]: the platform-wide off-limits list (ADR 0006).
//! * [`lease`]: one active instance of a service (connector, auditor).
//! * [`progress`]: what a coworker is doing while it works (ADR 0016).
//! * [`telemetry`]: logs and spans for the gateway and MCP servers, joined to the run trace.

#[cfg(feature = "queue")]
pub mod audit;
pub mod config;
#[cfg(feature = "queue")]
pub mod config_store;
pub mod context;
pub mod dates;
pub mod detect;
pub mod env;
pub mod eval;
#[cfg(feature = "queue")]
pub mod lease;
pub mod mcp;
pub mod offlimits;
pub mod progress;
#[cfg(feature = "queue")]
pub mod queue;
pub mod source;
pub mod telemetry;
pub mod thread;
pub mod token;
