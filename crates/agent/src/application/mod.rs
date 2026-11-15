//! The application: one use case, *answer a question as a coworker*. It orchestrates the domain
//! rules and the ports, and knows nothing about HTTP, NATS, ONNX or which model answers.
//!
//! * [`run`]: the agent loop (ADR 0008): checks on the question, tool turns, the final reply.
//! * `guard_input`: G2, before the model sees the question and the thread.
//! * `guard_tools`: G4, on every tool result.
//! * `guard_reply`: G5, the correction turn and the code checks before posting.
//! * `classify`: running the injection scorer off the async runtime.
//! * `model_call`: one model call with its span.
//! * `prompt`: the run's messages and the instructions the loop adds.
//! * [`error`]: why a run failed, with the verdicts it had recorded.

pub mod error;
pub mod run;

mod classify;
mod guard_input;
mod guard_reply;
mod guard_tools;
mod model_call;
mod prompt;

use crate::domain::verdict::{Action, Guards, Verdict};
use crate::observability::spans;

/// Records a verdict: kept for the report and the audit log, and an event on the current span.
/// "Allow" verdicts are neither kept nor logged.
fn record(guards: &mut Guards, v: Verdict) {
    if v.action != Action::Allow {
        spans::verdict_event(&v);
    }
    guards.push(v);
}
