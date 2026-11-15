//! The agent loop (ADR 0008): one run of one coworker on one question.
//!
//!   1. G2 checks on the question and the thread (`guard_input`).
//!   2. Tool turns ([`tool_turns`]): the model calls tools until it has what it needs; each result
//!      is screened (G4). An answer written before any tool call is sent back once (G5 no lookup).
//!   3. The reply ([`reply`]): the envelope, one correction turn for what the model can fix, the
//!      rendered message, then the code checks before posting (G5).
//!
//! A run that fails still returns the verdicts it recorded (in [`RunError`]), so they reach the
//! audit log.

mod reply;
mod tool_turns;

use super::error::{RunError, RunErrorKind};
use super::{guard_input, prompt};
use crate::domain::message::{Message, Usage};
use crate::domain::report::{RunReport, RunResult};
use crate::domain::rules::ToolNames;
use crate::domain::verdict::Guards;
use crate::observability::{Parent, capture_content, genai, spans};
use crate::ports::injection::InjectionScorer;
use crate::ports::model::ChatModel;
use crate::ports::progress::{Progress, ProgressStep};
use crate::ports::tools::Registry;
use coworker_core::config::{CoworkerConfig, PLATFORM_INSTRUCTIONS_VERSION};
use coworker_core::context::RunContext;
use std::future::Future;
use std::sync::Arc;
use tracing::{Instrument, Span};

/// What a run uses from outside.
pub struct Deps<'a, M> {
    pub model: &'a M,
    /// The tools this run's token allows (empty: the run has none).
    pub tools: &'a Registry,
    /// The injection classifier, when its model files are present.
    pub scorer: Option<&'a Arc<dyn InjectionScorer>>,
    /// Where progress steps go (the worker); None for evals.
    pub progress: Progress<'a>,
}

/// One question for one coworker.
pub struct Question<'a> {
    pub config: &'a CoworkerConfig,
    pub ctx: &'a RunContext,
    pub messages: Vec<Message>,
    /// The caller's conversation id (a Mattermost thread, an eval session), if any.
    pub conversation_id: Option<&'a str>,
    /// The trace to join.
    pub parent: Parent,
}

/// Everything the run builds up. Owned outside the loop, so a run that fails or times out
/// still has its verdicts.
struct State {
    messages: Vec<Message>,
    report: RunReport,
    usage: Usage,
    guards: Guards,
    /// A tool result contained an injection: the reply says it was ignored.
    tool_injection: bool,
    steps: u32,
}

impl State {
    fn new(
        config: &CoworkerConfig,
        ctx: &RunContext,
        incoming: Vec<Message>,
        trace_id: String,
    ) -> Self {
        State {
            messages: prompt::opening(config, ctx.requester.as_deref(), incoming),
            report: RunReport {
                coworker: config.id.clone(),
                config_version: config.config_version,
                template: config.template().versioned_id(),
                platform_instructions: PLATFORM_INSTRUCTIONS_VERSION,
                trace_id,
                ..Default::default()
            },
            usage: Usage::default(),
            guards: Guards::default(),
            tool_injection: false,
            steps: 0,
        }
    }
}

pub async fn run<M: ChatModel>(deps: &Deps<'_, M>, q: Question<'_>) -> Result<RunResult, RunError> {
    let span = open_span(deps, &q);
    let mut state = State::new(q.config, q.ctx, q.messages, spans::trace_id(&span));
    let outcome = within_time_limit(
        q.config,
        answer(deps, q.config, q.ctx.requester.as_deref(), &mut state).instrument(span.clone()),
    )
    .await;
    close(&span, state, outcome)
}

/// The `invoke_agent` span: what the run is for, its input, and how much of the thread it sees
/// (ADR 0011).
fn open_span<M: ChatModel>(deps: &Deps<'_, M>, q: &Question<'_>) -> Span {
    let span = spans::agent(
        &q.parent,
        q.config,
        q.ctx,
        deps.model.provider_name(),
        deps.model.model(),
        q.conversation_id,
    );
    if capture_content() {
        genai::record_input(&span, &q.messages);
    }
    if let Some(t) = q
        .messages
        .iter()
        .filter_map(|m| m.content.as_deref())
        .find_map(coworker_core::thread::parse)
    {
        spans::record_thread(&span, &t);
    }
    span
}

/// The coworker's `run_timeout_secs`: a run that takes longer fails as timed out.
async fn within_time_limit(
    config: &CoworkerConfig,
    work: impl Future<Output = Result<String, RunErrorKind>>,
) -> Result<String, RunErrorKind> {
    let secs = config.limits.run_timeout_secs;
    tokio::time::timeout(std::time::Duration::from_secs(secs), work)
        .await
        .unwrap_or(Err(RunErrorKind::TimedOut { secs }))
}

/// The result, recorded on the span: the answer and its report, or the error with the verdicts
/// recorded before it.
fn close(
    span: &Span,
    state: State,
    outcome: Result<String, RunErrorKind>,
) -> Result<RunResult, RunError> {
    match outcome {
        Ok(text) => {
            genai::record_usage(span, state.usage);
            if capture_content() {
                genai::record_output(span, &Message::assistant(text.clone()), "stop");
            }
            let mut report = state.report;
            report.guardrails = state.guards.verdicts;
            Ok(RunResult {
                answer: text,
                report,
                usage: state.usage,
            })
        }
        Err(kind) => {
            let error = RunError {
                kind,
                verdicts: state.guards.verdicts,
                trace_id: state.report.trace_id,
            };
            genai::record_error(span, error.kind_name(), &error.to_string());
            tracing::error!(parent: span, error = %error, outage = error.is_outage(), "agent run failed");
            Err(error)
        }
    }
}

/// The run's work, inside its span and its time limit. Returns the text to post.
async fn answer<M: ChatModel>(
    deps: &Deps<'_, M>,
    config: &CoworkerConfig,
    requester: Option<&str>,
    s: &mut State,
) -> Result<String, RunErrorKind> {
    let input = guard_input::check(&mut s.messages, &mut s.guards, deps.scorer, requester).await;
    if deps.tools.names().contains(&"propose_ticket") {
        let note = prompt::ticket_details_given(&s.messages);
        s.messages.extend(note);
    }
    tool_turns::run(deps, config, s, !input.off_limits.is_empty()).await?;
    let tools = ToolNames::new(&deps.tools.names());
    let draft = reply::draft(deps, config, s).await?;
    let envelope = reply::correct_once(deps.model, config, s, draft, &tools).await?;
    let text = reply::render(s, envelope);
    Ok(reply::finish(s, text, &tools, input.thread_injection))
}

/// One progress step (ADR 0016): numbered here, so the span event and the published step carry
/// the same `seq`.
fn step(progress: Progress<'_>, s: &mut State, label: &'static str) {
    let Some(sink) = progress else { return };
    s.steps += 1;
    spans::progress_event(label, s.steps);
    sink(ProgressStep {
        label,
        seq: s.steps,
    });
}

#[cfg(test)]
mod tests;
