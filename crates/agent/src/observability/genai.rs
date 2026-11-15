//! OpenTelemetry GenAI semantic conventions: attribute names and recording helpers.
//!
//! Spec: https://github.com/open-telemetry/semantic-conventions-genai (status: Development).
//! Every span attribute key lives here, so no other module spells one by hand, and platform
//! compatibility can be adjusted in one place.
//!
//! Who reads what (checked against each platform's docs/source, 2026-11):
//!   * Promptfoo trajectory assertions: `gen_ai.tool.name`, `gen_ai.tool.call.arguments`.
//!   * Langfuse: observation type from `gen_ai.operation.name` (chat -> generation,
//!     invoke_agent -> agent, execute_tool -> tool); model from `gen_ai.request.model`;
//!     usage from `gen_ai.usage.*`; environment from `deployment.environment.name`;
//!     input/output from `input.value` / `output.value` (not `gen_ai.input.messages`).
//!   * Arize Phoenix: OpenInference `input.value` / `output.value`.
//!   * LangSmith: `gen_ai.input.messages` / `gen_ai.output.messages`, `gen_ai.tool.name`, usage.
//!
//! So we emit the semconv attributes, plus `input.value`/`output.value` as a compatibility alias.

use crate::domain::message::{Message, Role, Usage};
use opentelemetry::{Array, StringValue, Value};
use serde_json::{Value as Json, json};
use tracing_opentelemetry::OpenTelemetrySpanExt;

// ---- attribute keys (semconv) ----------------------------------------------
pub const OPERATION_NAME: &str = "gen_ai.operation.name";
pub const PROVIDER_NAME: &str = "gen_ai.provider.name";
pub const AGENT_ID: &str = "gen_ai.agent.id";
pub const AGENT_NAME: &str = "gen_ai.agent.name";
pub const AGENT_DESCRIPTION: &str = "gen_ai.agent.description";
pub const CONVERSATION_ID: &str = "gen_ai.conversation.id";
pub const REQUEST_MODEL: &str = "gen_ai.request.model";
pub const RESPONSE_MODEL: &str = "gen_ai.response.model";
pub const RESPONSE_ID: &str = "gen_ai.response.id";
pub const RESPONSE_FINISH_REASONS: &str = "gen_ai.response.finish_reasons";
pub const OUTPUT_TYPE: &str = "gen_ai.output.type";
pub const USAGE_INPUT_TOKENS: &str = "gen_ai.usage.input_tokens";
pub const USAGE_OUTPUT_TOKENS: &str = "gen_ai.usage.output_tokens";
pub const TOOL_NAME: &str = "gen_ai.tool.name";
pub const TOOL_DESCRIPTION: &str = "gen_ai.tool.description";
pub const TOOL_TYPE: &str = "gen_ai.tool.type";
pub const TOOL_CALL_ID: &str = "gen_ai.tool.call.id";
// Opt-in (sensitive) content attributes.
pub const INPUT_MESSAGES: &str = "gen_ai.input.messages";
pub const OUTPUT_MESSAGES: &str = "gen_ai.output.messages";
pub const SYSTEM_INSTRUCTIONS: &str = "gen_ai.system_instructions";
pub const TOOL_DEFINITIONS: &str = "gen_ai.tool.definitions";
pub const TOOL_CALL_ARGUMENTS: &str = "gen_ai.tool.call.arguments";
pub const TOOL_CALL_RESULT: &str = "gen_ai.tool.call.result";
// General semconv.
pub const ERROR_TYPE: &str = "error.type";
pub const SERVER_ADDRESS: &str = "server.address";
pub const SERVER_PORT: &str = "server.port";
pub const MESSAGING_DELIVERY_COUNT: &str = "messaging.delivery_count";
// App-specific (not semconv): the Tool outcome kind, ok | rejected | invalid_call (see GLOSSARY.md).
pub const TOOL_OUTCOME: &str = "coworker.tool.outcome";
// App-specific: the model wrote its tool call(s) as text and the agent recovered them (chat span).
pub const TOOL_CALLS_FROM_TEXT: &str = "coworker.tool_calls_from_text";
// App-specific: who the run is for and what it used (ADR 0007), on the agent span.
pub const COWORKER_ID: &str = "coworker.id";
pub const COWORKER_CONFIG_VERSION: &str = "coworker.config_version";
pub const COWORKER_TEMPLATE: &str = "coworker.template";
pub const COWORKER_PLATFORM_INSTRUCTIONS: &str = "coworker.platform_instructions";
pub const COWORKER_REQUESTER: &str = "coworker.requester";
pub const COWORKER_CHANNEL: &str = "coworker.channel";
// App-specific: how much of the thread the run sees (ADR 0011), on the agent span.
pub const THREAD_POSTS: &str = "coworker.thread.posts";
pub const THREAD_LEFT_OUT: &str = "coworker.thread.left_out";
pub const THREAD_TOKENS: &str = "coworker.thread.tokens";
// App-specific: one queue job (ADR 0009), on the worker's job span.
pub const JOB_ID: &str = "coworker.job_id";
pub const JOB_SOURCE: &str = "coworker.source";
// App-specific: the injection classifier's span (ADR 0008, P2-06).
pub const CLASSIFIER_SCORE: &str = "guard.classifier.score";
pub const CLASSIFIER_LATENCY_MS: &str = "guard.classifier.latency_ms";
pub const CLASSIFIER_CHARS: &str = "guard.classifier.chars";
pub const CLASSIFIER_SEGMENTS: &str = "guard.classifier.segments";
// Compatibility aliases (OpenInference), read by Langfuse and Phoenix for input/output display.
pub const COMPAT_INPUT_VALUE: &str = "input.value";
pub const COMPAT_INPUT_MIME: &str = "input.mime_type";
pub const COMPAT_OUTPUT_VALUE: &str = "output.value";
pub const COMPAT_OUTPUT_MIME: &str = "output.mime_type";

// ---- well-known values ------------------------------------------------------
pub mod op {
    pub const INVOKE_AGENT: &str = "invoke_agent";
    pub const CHAT: &str = "chat";
    pub const EXECUTE_TOOL: &str = "execute_tool";
}

/// A count as a span attribute value (OTel integers are i64).
pub fn int(n: impl TryInto<i64>) -> i64 {
    n.try_into().unwrap_or(i64::MAX)
}

/// Span-status error: sets `otel.status_code=ERROR` (via tracing-opentelemetry) and `error.type`.
pub fn record_error(span: &tracing::Span, error_type: &str, message: &str) {
    span.record("otel.status_code", "ERROR");
    span.record("otel.status_message", message);
    span.set_attribute(ERROR_TYPE, error_type.to_string());
}

pub fn record_usage(span: &tracing::Span, usage: Usage) {
    span.set_attribute(USAGE_INPUT_TOKENS, int(usage.input));
    span.set_attribute(USAGE_OUTPUT_TOKENS, int(usage.output));
}

pub fn record_finish_reasons(span: &tracing::Span, reasons: &[&str]) {
    let values: Vec<StringValue> = reasons
        .iter()
        .map(|r| StringValue::from(r.to_string()))
        .collect();
    span.set_attribute(RESPONSE_FINISH_REASONS, Value::Array(Array::String(values)));
}

/// Opt-in content: input messages (semconv schema) + system instructions + compat alias.
pub fn record_input(span: &tracing::Span, messages: &[Message]) {
    let (system, rest) = to_semconv_input(messages);
    let input = rest.to_string();
    if let Some(sys) = system {
        span.set_attribute(SYSTEM_INSTRUCTIONS, sys.to_string());
    }
    span.set_attribute(INPUT_MESSAGES, input.clone());
    span.set_attribute(COMPAT_INPUT_VALUE, input);
    span.set_attribute(COMPAT_INPUT_MIME, "application/json");
}

/// Opt-in content: output messages (semconv schema) + compat alias.
pub fn record_output(span: &tracing::Span, message: &Message, finish_reason: &str) {
    let mut m = to_semconv_message(message);
    m["finish_reason"] = json!(finish_reason);
    let output = json!([m]).to_string();
    span.set_attribute(OUTPUT_MESSAGES, output.clone());
    span.set_attribute(COMPAT_OUTPUT_VALUE, output);
    span.set_attribute(COMPAT_OUTPUT_MIME, "application/json");
}

/// Opt-in content on `execute_tool` spans.
pub fn record_tool_io(span: &tracing::Span, arguments: &str, result: &Json) {
    span.set_attribute(TOOL_CALL_ARGUMENTS, arguments.to_string());
    span.set_attribute(TOOL_CALL_RESULT, result.to_string());
    span.set_attribute(COMPAT_INPUT_VALUE, arguments.to_string());
    span.set_attribute(COMPAT_OUTPUT_VALUE, result.to_string());
}

/// Opt-in: tool definitions available to the model.
pub fn record_tool_definitions(span: &tracing::Span, definitions: &Json) {
    span.set_attribute(TOOL_DEFINITIONS, definitions.to_string());
}

/// Input and output of a span that isn't a model call (a job, the classifier), for Langfuse.
pub fn record_io(span: &tracing::Span, input: &Json, output: &Json) {
    coworker_core::telemetry::record_io(span, input, output);
}

// ---- message conversion: OpenAI chat format -> GenAI semconv message schema --------
//   { "role": "...", "parts": [ {"type":"text","content":...},
//                               {"type":"tool_call","id":...,"name":...,"arguments":{...}},
//                               {"type":"tool_call_response","id":...,"response":...} ] }

fn to_semconv_input(messages: &[Message]) -> (Option<Json>, Json) {
    let system: Vec<Json> = messages
        .iter()
        .filter(|m| m.role.is_instruction())
        .filter_map(|m| m.content.as_ref())
        .map(|c| json!({ "type": "text", "content": c }))
        .collect();
    let rest: Vec<Json> = messages
        .iter()
        .filter(|m| !m.role.is_instruction())
        .map(to_semconv_message)
        .collect();
    ((!system.is_empty()).then(|| json!(system)), json!(rest))
}

fn to_semconv_message(m: &Message) -> Json {
    let mut parts = Vec::new();
    if m.role == Role::Tool {
        let response = m
            .content
            .as_deref()
            .and_then(|c| serde_json::from_str::<Json>(c).ok())
            .unwrap_or_else(|| json!(m.content));
        parts.push(
            json!({ "type": "tool_call_response", "id": m.tool_call_id, "response": response }),
        );
    } else if let Some(c) = &m.content {
        parts.push(json!({ "type": "text", "content": c }));
    }
    for call in &m.tool_calls {
        let args = serde_json::from_str::<Json>(&call.function.arguments)
            .unwrap_or_else(|_| json!(call.function.arguments));
        parts.push(json!({ "type": "tool_call", "id": call.id, "name": call.function.name, "arguments": args }));
    }
    json!({ "role": m.role.as_str(), "parts": parts })
}
