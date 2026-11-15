//! Observability, used by every layer: tracing spans exported as OpenTelemetry (OTLP/HTTP).
//!
//! * [`setup`]: the exporter and log output, configured by the standard `OTEL_*` variables.
//! * [`genai`]: every span attribute key and how content is recorded (GenAI semconv). No other
//!   module spells an attribute key by hand.
//! * [`spans`]: the spans of one run (`invoke_agent` → `chat` / `execute_tool` / classifier).
//!
//! It is a shared module rather than an adapter because tracing is cross-cutting: the
//! application creates its spans through it, and it knows nothing about the application.

pub mod genai;
pub mod setup;
pub mod spans;

use std::sync::OnceLock;

static CAPTURE_CONTENT: OnceLock<bool> = OnceLock::new();

/// Records prompts, outputs and tool payloads on spans: GenAI semconv makes content opt-in
/// because it may be sensitive (`OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT=true`).
/// Set once at start; off until then (and in tests).
pub fn capture_content() -> bool {
    CAPTURE_CONTENT.get().copied().unwrap_or(false)
}

pub fn set_capture_content(on: bool) {
    let _ = CAPTURE_CONTENT.set(on);
}

/// The trace a run joins: the caller's W3C trace context (promptfoo's `traceparent`, or the
/// connector's intake span carried in the job). Opaque outside this module.
#[derive(Clone, Default)]
pub struct Parent(opentelemetry::Context);

impl Parent {
    /// From a `traceparent` header value; an empty parent when there is none.
    pub fn from_traceparent(traceparent: Option<&str>) -> Self {
        Parent(coworker_core::telemetry::parent_from(traceparent))
    }

    /// From incoming HTTP headers.
    pub fn from_headers(headers: &http::HeaderMap) -> Self {
        Parent(opentelemetry::global::get_text_map_propagator(|p| {
            p.extract(&opentelemetry_http::HeaderExtractor(headers))
        }))
    }

    /// The current span's context: a run started inside it becomes its child.
    pub fn current() -> Self {
        use tracing_opentelemetry::OpenTelemetrySpanExt;
        Parent(tracing::Span::current().context())
    }
}

/// The current span's W3C `traceparent`, to pass the trace on to another service.
pub fn current_traceparent() -> Option<String> {
    coworker_core::telemetry::current_traceparent()
}

/// The current span's trace id, for the audit log (None when not traced).
pub fn current_trace_id() -> Option<String> {
    Some(spans::trace_id(&tracing::Span::current()))
        .filter(|t| !t.is_empty() && t.chars().any(|c| c != '0'))
}
