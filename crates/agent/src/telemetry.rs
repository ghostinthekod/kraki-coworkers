//! OpenTelemetry setup: `tracing` spans -> OTLP/HTTP (protobuf).
//!
//! Configured entirely through standard OTel env vars, so the same binary can
//! point at a Collector, Promptfoo's receiver or Langfuse without code changes:
//!   OTEL_EXPORTER_OTLP_ENDPOINT   e.g. http://otel-collector:4318
//!   OTEL_SERVICE_NAME             defaults to "coworker-agent"
//!   OTEL_RESOURCE_ATTRIBUTES      e.g. deployment.environment.name=eval
//!   OTEL_BSP_SCHEDULE_DELAY       batch flush interval in ms (lower it for evals)
//!   OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT=true
//!                                 opt in to recording prompts, outputs and tool payloads

use opentelemetry::{global, trace::TracerProvider as _};
use opentelemetry_otlp::{Protocol, SpanExporter, WithExportConfig};
use opentelemetry_sdk::{Resource, propagation::TraceContextPropagator, trace::SdkTracerProvider};
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, util::SubscriberInitExt};

pub fn init() -> anyhow::Result<SdkTracerProvider> {
    // W3C trace context, so callers (Promptfoo) can pass `traceparent` and own the trace.
    global::set_text_map_propagator(TraceContextPropagator::new());

    let exporter = SpanExporter::builder()
        .with_http()
        .with_protocol(Protocol::HttpBinary)
        .build()?;

    let service_name =
        std::env::var("OTEL_SERVICE_NAME").unwrap_or_else(|_| "coworker-agent".to_string());
    let provider = SdkTracerProvider::builder()
        .with_resource(Resource::builder().with_service_name(service_name).build())
        .with_batch_exporter(exporter)
        .build();
    global::set_tracer_provider(provider.clone());

    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with(tracing_subscriber::fmt::layer().compact())
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("coworker-agent")))
        .init();

    Ok(provider)
}

/// GenAI semconv makes message content opt-in because it may be sensitive.
pub fn capture_content() -> bool {
    std::env::var("OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT")
        .map(|v| v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}
