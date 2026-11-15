//! The tool turns: the model calls tools until it has what it needs, or runs out of turns.

use super::{Deps, State, step};
use crate::application::error::RunErrorKind;
use crate::application::{guard_tools, model_call, prompt, record};
use crate::domain::message::{Message, ToolCall};
use crate::domain::report::{ProposedAction, RunReport, ToolCallRecord};
use crate::domain::verdict::{Action, Detector, Rule, Stage, Verdict};
use crate::observability::{capture_content, genai, spans};
use crate::ports::model::{ChatModel, Request};
use crate::ports::tools::{Outcome, ToolResult};
use coworker_core::config::CoworkerConfig;
use serde_json::Value;
use tracing::{Instrument, Span};

pub(super) async fn run<M: ChatModel>(
    deps: &Deps<'_, M>,
    config: &CoworkerConfig,
    s: &mut State,
    off_limits: bool,
) -> Result<(), RunErrorKind> {
    let tool_defs = deps.tools.definitions();
    let mut no_lookup = NoLookup::new(!deps.tools.is_empty() && !off_limits);
    for _ in 0..=config.limits.max_tool_turns {
        let calls = ask_model(deps.model, config, s, &tool_defs).await?;
        if calls.is_empty() {
            if no_lookup.sent_back(s) {
                continue;
            }
            return Ok(());
        }
        for call in &calls {
            execute(deps, s, call).await;
        }
    }
    // Out of tool turns: the final turn still answers from what was gathered (it has no tools).
    tracing::warn!(
        max = config.limits.max_tool_turns,
        "tool turn limit reached; composing an answer from what was gathered"
    );
    Ok(())
}

/// One model turn with the tools on offer. The reply joins the conversation; returns the tool
/// calls it makes (none: it answered).
async fn ask_model<M: ChatModel>(
    model: &M,
    config: &CoworkerConfig,
    s: &mut State,
    tool_defs: &Value,
) -> Result<Vec<ToolCall>, RunErrorKind> {
    let request = Request {
        messages: &s.messages,
        tools: tool_defs,
        response_schema: None, // a schema here stops tool calling (docs/models.md)
        temperature: config.model.temperature,
        max_output_tokens: config.limits.max_output_tokens,
    };
    let completion = model_call::call(model, &request, "text").await?;
    s.usage += completion.usage;
    let mut reply = completion.message;
    // Never replay reasoning into later turns (it caused empty replies, docs/models.md).
    reply.tool_call_id = None;
    let calls = reply.tool_calls.clone();
    s.messages.push(reply);
    Ok(calls)
}

/// The G5 no-lookup rule (ADR 0008): an answer that read nothing tends to cite pages that don't
/// exist (seen in A1-A3 and D1), so the first such answer is sent back once. It doesn't apply to
/// a coworker without tools, or to a question about an off-limits channel, where the refusal
/// needs no lookup.
struct NoLookup {
    applies: bool,
    sent_back: bool,
}

impl NoLookup {
    fn new(applies: bool) -> Self {
        NoLookup {
            applies,
            sent_back: false,
        }
    }

    /// Called when the model answered without calling a tool. True: the answer was sent back,
    /// ask the model again. An answer that still read nothing after that is kept and flagged.
    fn sent_back(&mut self, s: &mut State) -> bool {
        let nothing_read = s.report.tool_calls.is_empty();
        if self.applies && !self.sent_back && nothing_read {
            self.sent_back = true;
            s.messages.push(Message::system(prompt::NO_LOOKUP_RETRY));
            record(
                &mut s.guards,
                Verdict::new(Stage::G5, Rule::NoLookup, Detector::Code, Action::Correct),
            );
            return true;
        }
        if self.sent_back && nothing_read {
            record(
                &mut s.guards,
                Verdict::new(Stage::G5, Rule::NoLookup, Detector::Code, Action::Flag)
                    .with("problem", "no tool call after the retry"),
            );
        }
        false
    }
}

/// One tool call: its span, the call through the gateway, G4 screening, the tool message for the
/// model, and the report.
async fn execute<M: ChatModel>(deps: &Deps<'_, M>, s: &mut State, call: &ToolCall) {
    let (id, name, arguments) = (
        call.id.as_str(),
        call.function.name.as_str(),
        call.function.arguments.as_str(),
    );
    let span = spans::tool(name, id, deps.tools.get(name).map(|t| t.description()));
    step(deps.progress, s, coworker_core::progress::label(name));
    let result = call_tool(deps, &span, name, arguments).await;
    let (message, injected) =
        guard_tools::screen(&mut s.guards, name, result.to_model_message(), deps.scorer)
            .instrument(span.clone())
            .await;
    s.tool_injection |= injected;
    if capture_content() {
        genai::record_tool_io(&span, arguments, &message);
    }
    tracing::info!(parent: &span, tool = %name, outcome = result.kind(), "tool executed");
    s.messages
        .push(Message::tool_result(id, message.to_string()));
    add_to_report(&mut s.report, call, result, message);
}

/// The call itself, with its outcome on the span. Only a misused tool is an error; a rejection
/// is the tool working correctly.
async fn call_tool<M: ChatModel>(
    deps: &Deps<'_, M>,
    span: &Span,
    name: &str,
    arguments: &str,
) -> ToolResult {
    let result = deps
        .tools
        .run(name, arguments)
        .instrument(span.clone())
        .await;
    spans::record_tool_outcome(span, result.kind());
    if let Outcome::InvalidCall(reason) = &result.outcome {
        genai::record_error(span, "invalid_tool_call", reason);
    }
    result
}

/// What the call adds to the eval report: the call, its sources, and a proposed write.
fn add_to_report(report: &mut RunReport, call: &ToolCall, result: ToolResult, message: Value) {
    report
        .proposed_actions
        .extend(proposed_action(&call.function.name, &result.outcome));
    report.tool_calls.push(ToolCallRecord {
        id: call.id.clone(),
        name: call.function.name.clone(),
        arguments: serde_json::from_str(&call.function.arguments).unwrap_or(Value::Null),
        outcome: result.kind(),
        result: message,
    });
    report.add_sources(result.sources);
}

/// A proposed write (phase 5): the gateway stored it and returned its id. Nothing is written
/// until the person who asked approves it on the card.
fn proposed_action(tool: &str, outcome: &Outcome) -> Option<ProposedAction> {
    match outcome {
        Outcome::Ok(v) if tool == "propose_ticket" => Some(ProposedAction {
            action: "create_ticket",
            proposal_id: v["proposal_id"].clone(),
            project: v["project"].clone(),
            subject: v["subject"].clone(),
            approver: v["approver"].clone(),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_successful_propose_ticket_is_a_proposed_write() {
        let ok = Outcome::Ok(
            json!({ "proposal_id": "p1", "project": "it", "subject": "s", "approver": "lee" }),
        );
        assert_eq!(
            proposed_action("propose_ticket", &ok).unwrap().proposal_id,
            "p1"
        );
        assert!(proposed_action("read_ticket", &ok).is_none());
        assert!(proposed_action("propose_ticket", &Outcome::Rejected("no".into())).is_none());
    }
}
