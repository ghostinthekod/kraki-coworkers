//! Tracing for the gateway and the MCP servers (P2-06): `tracing` spans to OTLP/HTTP, joined to
//! the agent's run trace through W3C `traceparent`, so one trial is one trace from promptfoo to
//! the Gitea call made as the requester.
//!
//! The service passes its [`Settings`] (read in its `settings.rs` through
//! `coworker_core::env::Platform`). No endpoint: logs only, no export. The OpenTelemetry SDK still
//! reads its own standard variables (OTEL_RESOURCE_ATTRIBUTES, OTEL_BSP_*), as the OTel spec defines.
//!
//! These spans deliberately don't use `gen_ai.*` attributes: the GenAI spans (`execute_tool`)
//! belong to the agent, and graders count them (grade_semconv.js, trajectory assertions).

use opentelemetry::{Context, global, propagation::Extractor, propagation::Injector, trace::TracerProvider as _};
use opentelemetry_otlp::{Protocol, SpanExporter, WithExportConfig};
use opentelemetry_sdk::{Resource, propagation::TraceContextPropagator, trace::SdkTracerProvider};
use std::collections::HashMap;
use tracing_opentelemetry::OpenTelemetrySpanExt;
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, util::SubscriberInitExt};

/// How a service logs and traces.
#[derive(Clone, Debug)]
pub struct Settings {
    /// OTEL_SERVICE_NAME, else the service's own name.
    pub service_name: String,
    /// OTEL_EXPORTER_OTLP_ENDPOINT; None: no span export.
    pub otlp_endpoint: Option<String>,
    /// RUST_LOG, else "info".
    pub log_filter: String,
    /// OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT=true: inputs and outputs on spans.
    pub capture_content: bool,
}

static CAPTURE_CONTENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Sets up JSON logs (the audit log reads them) and, with an OTLP endpoint, span export.
/// Keep the returned provider alive and shut it down on exit to flush spans.
pub fn init(settings: &Settings) -> anyhow::Result<Option<SdkTracerProvider>> {
    global::set_text_map_propagator(TraceContextPropagator::new());
    CAPTURE_CONTENT.store(settings.capture_content, std::sync::atomic::Ordering::Relaxed);
    let filter = EnvFilter::try_new(&settings.log_filter).unwrap_or_else(|_| EnvFilter::new("info"));
    let logs = tracing_subscriber::fmt::layer().json();
    let Some(endpoint) = &settings.otlp_endpoint else {
        tracing_subscriber::registry().with(filter).with(logs).init();
        return Ok(None);
    };
    let traces = format!("{}/v1/traces", endpoint.trim_end_matches('/'));
    let exporter = SpanExporter::builder().with_http().with_protocol(Protocol::HttpBinary).with_endpoint(traces).build()?;
    let service = settings.service_name.clone();
    let provider = SdkTracerProvider::builder().with_resource(Resource::builder().with_service_name(service.clone()).build()).with_batch_exporter(exporter).build();
    global::set_tracer_provider(provider.clone());
    tracing_subscriber::registry().with(filter).with(logs).with(tracing_opentelemetry::layer().with_tracer(provider.tracer(service))).init();
    Ok(Some(provider))
}

struct Map<'a>(&'a mut HashMap<String, String>);
impl Injector for Map<'_> {
    fn set(&mut self, key: &str, value: String) {
        self.0.insert(key.to_string(), value);
    }
}
struct One<'a>(Option<&'a str>);
impl Extractor for One<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        if key == "traceparent" { self.0 } else { None }
    }
    fn keys(&self) -> Vec<&str> {
        vec!["traceparent"]
    }
}

/// Content capture is opt-in, like the agent's GenAI spans (it may hold sensitive text); set by
/// [`init`] from the service's settings.
pub fn capture_content() -> bool {
    CAPTURE_CONTENT.load(std::sync::atomic::Ordering::Relaxed)
}

/// Longest input or output kept on a span, in characters.
const IO_MAX: usize = 8000;

fn clip(v: &serde_json::Value) -> String {
    let s = v.to_string();
    if s.chars().count() <= IO_MAX {
        return s;
    }
    let mut out: String = s.chars().take(IO_MAX).collect();
    out.push_str(&format!("… [{} more characters]", s.chars().count() - IO_MAX));
    out
}

/// Input and output on a span, in the attributes Langfuse shows as the observation's Input and
/// Output (the gateway's and MCP servers' spans have no GenAI attributes; see the module docs).
pub fn record_io(span: &tracing::Span, input: &serde_json::Value, output: &serde_json::Value) {
    if !capture_content() {
        return;
    }
    span.set_attribute("langfuse.observation.input", clip(input));
    span.set_attribute("langfuse.observation.output", clip(output));
}

/// The trace context a caller sent, to parent this service's span on.
pub fn parent_from(traceparent: Option<&str>) -> Context {
    global::get_text_map_propagator(|p| p.extract(&One(traceparent)))
}

/// `traceparent` for the current span, to pass on to the next service. None outside a trace.
pub fn current_traceparent() -> Option<String> {
    let cx = tracing::Span::current().context();
    let mut map = HashMap::new();
    global::get_text_map_propagator(|p| p.inject_context(&cx, &mut Map(&mut map)));
    map.remove("traceparent")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_traceparent_round_trips_through_the_propagator() {
        global::set_text_map_propagator(TraceContextPropagator::new());
        let tp = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        let cx = parent_from(Some(tp));
        let mut map = HashMap::new();
        global::get_text_map_propagator(|p| p.inject_context(&cx, &mut Map(&mut map)));
        assert_eq!(map.get("traceparent").map(String::as_str), Some(tp));
    }
}
