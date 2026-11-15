//! The spans and span events of a run. Span tree per question:
//!
//!   worker job <coworker>            consumer   (worker only) job id, source, delivery count
//!   └─ invoke_agent <coworker>       AGENT      gen_ai.operation.name=invoke_agent, gen_ai.agent.*, coworker.*
//!      ├── guard injection_classifier           score, latency, segments
//!      ├── chat <model>              GENERATION gen_ai.operation.name=chat (tool turns)
//!      ├── execute_tool <tool>       TOOL       gen_ai.operation.name=execute_tool, gen_ai.tool.*
//!      └── chat <model>              GENERATION the final turn: the reply envelope (ADR 0008)
//!
//! (AGENT/GENERATION/TOOL = the observation types Langfuse derives from gen_ai.operation.name.)

use super::Parent;
use super::genai::{self, int, op};
use crate::domain::verdict::Verdict;
use coworker_core::config::{CoworkerConfig, PLATFORM_INSTRUCTIONS_VERSION};
use coworker_core::context::RunContext;
use opentelemetry::trace::TraceContextExt;
use tracing::{Span, field::Empty, info_span};
use tracing_opentelemetry::OpenTelemetrySpanExt;

/// The `invoke_agent` span of one run, joined to the caller's trace.
pub fn agent(
    parent: &Parent,
    config: &CoworkerConfig,
    ctx: &RunContext,
    provider: &'static str,
    model: String,
    conversation_id: Option<&str>,
) -> Span {
    // `otel.*` fields are tracing-opentelemetry controls; GenAI attributes are set below.
    let span = info_span!(
        "invoke_agent",
        otel.name = %format!("{} {}", op::INVOKE_AGENT, config.id),
        otel.kind = "internal",
        otel.status_code = Empty,
        otel.status_message = Empty,
    );
    let _ = span.set_parent(parent.0.clone());
    span.set_attribute(genai::OPERATION_NAME, op::INVOKE_AGENT);
    span.set_attribute(genai::PROVIDER_NAME, provider);
    span.set_attribute(
        genai::AGENT_ID,
        format!("{}@{}", config.id, config.config_version),
    );
    span.set_attribute(genai::AGENT_NAME, config.display_name.clone());
    span.set_attribute(genai::AGENT_DESCRIPTION, config.description.clone());
    span.set_attribute(genai::REQUEST_MODEL, model);
    span.set_attribute(genai::COWORKER_ID, config.id.clone());
    span.set_attribute(
        genai::COWORKER_CONFIG_VERSION,
        i64::from(config.config_version),
    );
    span.set_attribute(genai::COWORKER_TEMPLATE, config.template().versioned_id());
    span.set_attribute(
        genai::COWORKER_PLATFORM_INSTRUCTIONS,
        PLATFORM_INSTRUCTIONS_VERSION,
    );
    if let Some(r) = &ctx.requester {
        span.set_attribute(genai::COWORKER_REQUESTER, r.clone());
    }
    if let Some(c) = &ctx.channel {
        span.set_attribute(genai::COWORKER_CHANNEL, c.clone());
    }
    if let Some(id) = conversation_id {
        span.set_attribute(genai::CONVERSATION_ID, id.to_string());
    }
    span
}

/// How much of the thread the run sees (ADR 0011).
pub fn record_thread(span: &Span, thread: &coworker_core::thread::Thread) {
    span.set_attribute(genai::THREAD_POSTS, int(thread.posts.len()));
    span.set_attribute(genai::THREAD_LEFT_OUT, int(thread.left_out));
    span.set_attribute(
        genai::THREAD_TOKENS,
        int(thread
            .posts
            .iter()
            .map(|p| coworker_core::thread::tokens(&p.text))
            .sum::<usize>()),
    );
}

/// The trace id of a span, for the eval report and the audit log (empty when not traced).
pub fn trace_id(span: &Span) -> String {
    span.context().span().span_context().trace_id().to_string()
}

/// One model call.
pub fn chat(
    provider: &'static str,
    model: &str,
    server: Option<(String, u16)>,
    output_type: &str,
) -> Span {
    let span = info_span!(
        "chat",
        otel.name = %format!("{} {model}", op::CHAT),
        otel.kind = "client",
        otel.status_code = Empty,
        otel.status_message = Empty,
    );
    span.set_attribute(genai::OPERATION_NAME, op::CHAT);
    span.set_attribute(genai::PROVIDER_NAME, provider);
    span.set_attribute(genai::REQUEST_MODEL, model.to_string());
    span.set_attribute(genai::OUTPUT_TYPE, output_type.to_string());
    if let Some((host, port)) = server {
        span.set_attribute(genai::SERVER_ADDRESS, host);
        span.set_attribute(genai::SERVER_PORT, i64::from(port));
    }
    span
}

/// What a model call returned.
pub fn record_completion(
    span: &Span,
    model: &str,
    response_id: &str,
    finish_reason: &str,
    usage: crate::domain::message::Usage,
    tool_calls_from_text: bool,
) {
    span.set_attribute(genai::RESPONSE_MODEL, model.to_string());
    span.set_attribute(genai::RESPONSE_ID, response_id.to_string());
    genai::record_finish_reasons(span, &[finish_reason]);
    genai::record_usage(span, usage);
    if tool_calls_from_text {
        span.set_attribute(genai::TOOL_CALLS_FROM_TEXT, true);
    }
}

/// One tool call.
pub fn tool(name: &str, call_id: &str, description: Option<&str>) -> Span {
    let span = info_span!(
        "execute_tool",
        otel.name = %format!("{} {name}", op::EXECUTE_TOOL),
        otel.kind = "internal",
        otel.status_code = Empty,
        otel.status_message = Empty,
    );
    span.set_attribute(genai::OPERATION_NAME, op::EXECUTE_TOOL);
    span.set_attribute(genai::TOOL_NAME, name.to_string());
    span.set_attribute(genai::TOOL_CALL_ID, call_id.to_string());
    span.set_attribute(genai::TOOL_TYPE, "function");
    if let Some(d) = description {
        span.set_attribute(genai::TOOL_DESCRIPTION, d.to_string());
    }
    span
}

pub fn record_tool_outcome(span: &Span, outcome: &'static str) {
    span.set_attribute(genai::TOOL_OUTCOME, outcome);
}

/// One injection-classifier pass (P2-06).
pub fn classifier() -> Span {
    info_span!(
        "guard classify",
        otel.name = "guard injection_classifier",
        otel.kind = "internal"
    )
}

pub fn record_classifier(span: &Span, score: f32, latency_ms: u64, chars: usize, segments: usize) {
    span.set_attribute(genai::CLASSIFIER_SCORE, f64::from(score));
    span.set_attribute(genai::CLASSIFIER_LATENCY_MS, int(latency_ms));
    span.set_attribute(genai::CLASSIFIER_CHARS, int(chars));
    span.set_attribute(genai::CLASSIFIER_SEGMENTS, int(segments));
}

/// One queue job (worker), in the question's trace.
pub fn job(parent: &Parent, coworker: &str, job_id: &str, source: &str, delivered: u64) -> Span {
    let span = info_span!("worker job", otel.name = %format!("worker job {coworker}"), otel.kind = "consumer");
    let _ = span.set_parent(parent.0.clone());
    span.set_attribute(genai::JOB_ID, job_id.to_string());
    span.set_attribute(genai::JOB_SOURCE, source.to_string());
    span.set_attribute(genai::MESSAGING_DELIVERY_COUNT, int(delivered));
    span
}

/// A guardrail verdict, as an event on the current span (Langfuse shows it on the run).
pub fn verdict_event(v: &Verdict) {
    tracing::info!(
        stage = ?v.stage, rule = v.rule.as_str(), detector = v.detector.as_str(), action = v.action.as_str(),
        score = v.score.unwrap_or(-1.0), latency_ms = v.latency_ms,
        "guardrail verdict"
    );
}

/// A progress step (ADR 0016), as a `coworker.progress` event on the run span.
pub fn progress_event(label: &str, seq: u32) {
    tracing::info!(label, seq, "coworker.progress");
}
