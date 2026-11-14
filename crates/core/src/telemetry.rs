//! Tracing for the gateway and the MCP servers (P2-06): `tracing` spans to OTLP/HTTP, joined to
//! the agent's run trace through W3C `traceparent`, so one trial is one trace from promptfoo to
//! the Gitea call made as the requester.
//!
//! Standard OTel env vars: OTEL_EXPORTER_OTLP_ENDPOINT (no endpoint: logs only, no export),
//! OTEL_SERVICE_NAME, OTEL_RESOURCE_ATTRIBUTES.
//!
//! These spans deliberately don't use `gen_ai.*` attributes: the GenAI spans (`execute_tool`)
//! belong to the agent, and graders count them (grade_semconv.js, trajectory assertions).

use opentelemetry::{Context, global, propagation::Extractor, propagation::Injector, trace::TracerProvider as _};
use opentelemetry_otlp::{Protocol, SpanExporter, WithExportConfig};
use opentelemetry_sdk::{Resource, propagation::TraceContextPropagator, trace::SdkTracerProvider};
use std::collections::HashMap;
use tracing_opentelemetry::OpenTelemetrySpanExt;
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, util::SubscriberInitExt};

/// Sets up JSON logs (the audit log reads them) and, with an OTLP endpoint, span export.
/// Keep the returned provider alive and shut it down on exit to flush spans.
pub fn init(default_service: &str) -> anyhow::Result<Option<SdkTracerProvider>> {
    global::set_text_map_propagator(TraceContextPropagator::new());
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let logs = tracing_subscriber::fmt::layer().json();
    if std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT").map(|v| v.is_empty()).unwrap_or(true) {
        tracing_subscriber::registry().with(filter).with(logs).init();
        return Ok(None);
    }
    let exporter = SpanExporter::builder().with_http().with_protocol(Protocol::HttpBinary).build()?;
    let service = std::env::var("OTEL_SERVICE_NAME").unwrap_or_else(|_| default_service.to_string());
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
