//! The domain: plain data and rules, with no I/O. Nothing here knows about HTTP, NATS, ONNX,
//! OpenTelemetry or the async runtime; `tests/layering.rs` checks that.
//!
//! * [`message`]: chat messages, tool calls and token usage, in the OpenAI shape the models speak.
//! * [`envelope`]: the reply envelope (ADR 0008) and how a chat message is rendered from it.
//! * [`verdict`]: guardrail verdicts (stage, rule, action) and the run's list of them.
//! * [`rules`]: the text detectors the guardrails use (secrets, personal data, tool names…).
//! * [`limits`]: G1 intake limits (ADR 0008, P2-05).
//! * [`report`]: what one run did, the `x_agent` eval report (ADR 0005).

pub mod envelope;
pub mod limits;
pub mod message;
pub mod report;
pub mod rules;
pub mod verdict;
