//! OpenTelemetry setup: `tracing` spans -> OTLP/HTTP (protobuf), plus compact logs on stdout.
//!
//! Configured entirely through standard OTel env vars, read by the SDK itself, so the same binary
//! can point at a Collector, promptfoo's receiver or Langfuse without code changes:
//!   OTEL_EXPORTER_OTLP_ENDPOINT   e.g. http://otel-collector:4318
//!   OTEL_SERVICE_NAME             defaults to "coworker-agent"
//!   OTEL_RESOURCE_ATTRIBUTES      e.g. deployment.environment.name=eval
//!   OTEL_BSP_SCHEDULE_DELAY       batch flush interval in ms (lower it for evals)
//! Logs are filtered by RUST_LOG (default `info`). Content capture is a setting (see `settings.rs`).

use opentelemetry::{global, trace::TracerProvider as _};
use opentelemetry_otlp::{Protocol, SpanExporter, WithExportConfig};
use opentelemetry_sdk::{Resource, propagation::TraceContextPropagator, trace::SdkTracerProvider};
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, util::SubscriberInitExt};

/// Starts the exporter and the subscriber. Keep the provider and pass it to [`shutdown`].
pub fn init(service_name: &str, capture_content: bool) -> anyhow::Result<SdkTracerProvider> {
    // W3C trace context, so callers (promptfoo, the connector) can pass `traceparent` and own the trace.
    global::set_text_map_propagator(TraceContextPropagator::new());
    super::set_capture_content(capture_content);

    let exporter = SpanExporter::builder()
        .with_http()
        .with_protocol(Protocol::HttpBinary)
        .build()?;
    let provider = SdkTracerProvider::builder()
        .with_resource(
            Resource::builder()
                .with_service_name(service_name.to_string())
                .build(),
        )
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

/// Flushes buffered spans. The OTLP HTTP client is blocking, so this runs off the async runtime.
pub async fn shutdown(provider: SdkTracerProvider) {
    match tokio::task::spawn_blocking(move || provider.shutdown()).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => eprintln!("telemetry shutdown failed: {e}"),
        Err(e) => eprintln!("telemetry shutdown task failed: {e}"),
    }
}
