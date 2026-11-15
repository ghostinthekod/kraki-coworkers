//! coworker-agent: the model loop behind every Foo coworker.
//!
//! The crate follows clean-architecture layering. Dependencies point inward only:
//!
//! ```text
//!   entry  ──►  application  ──►  ports  ──►  domain
//!     │              │              ▲
//!     └──► adapters ─┼──────────────┘   (adapters implement the ports)
//!                    ▼
//!              observability   (shared: spans and telemetry, used by every layer but domain)
//! ```
//!
//! * [`domain`]: plain data and rules (messages, the reply envelope, verdicts, detectors,
//!   intake limits). No I/O, no async runtime, no telemetry.
//! * [`ports`]: the traits the application needs (a chat model, tools, an injection scorer, a
//!   progress sink).
//! * [`application`]: the use case, answering a question as a coworker (the agent loop and its
//!   guardrails).
//! * [`adapters`]: the outside world behind the ports (model backends, the gateway, the token
//!   service, Keycloak, ONNX, the audit log, NATS progress).
//! * [`entry`]: the two entrances, the OpenAI-compatible HTTP API (evals) and the queue worker
//!   (Mattermost).
//! * [`settings`]: every environment variable, read once at start.
//! * [`observability`]: spans, attribute keys and the OTLP exporter.
//!
//! `main.rs` is the composition root: it reads the settings, builds the adapters and starts one
//! entrance. `tests/layering.rs` checks that the dependency rule holds.

pub mod adapters;
pub mod application;
pub mod domain;
pub mod entry;
pub mod observability;
pub mod ports;
pub mod settings;
