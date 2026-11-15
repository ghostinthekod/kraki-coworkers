//! Ports: what the application needs from the outside world, as traits and plain types. The
//! adapters implement them; tests use small fakes.
//!
//! * [`model`]: a chat model ([`model::ChatModel`]), with typed errors.
//! * [`tools`]: tools the model may call, and the registry of one run's tools.
//! * [`injection`]: a prompt-injection scorer.
//! * [`progress`]: where a run reports its steps (ADR 0016).

pub mod injection;
pub mod model;
pub mod progress;
pub mod tools;
