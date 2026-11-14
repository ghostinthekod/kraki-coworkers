//! coworker-agent: the model loop behind every Foo coworker.
//!
//! * Serves an OpenAI Chat Completions compatible API (`POST /v1/chat/completions`), with the
//!   eval extensions from ADR 0005 (signed eval context, `x_agent` report).
//! * Runs one coworker config per request (ADR 0007): platform, template and team instructions,
//!   limits, and the tools derived from its scope.
//! * Emits OpenTelemetry spans following the GenAI semantic conventions:
//!   `invoke_agent` -> `chat` (one per model call) -> `execute_tool` (one per tool call).
//! * With `ROLE=worker`, takes jobs from the NATS queue instead (phase 3, `worker.rs`).

mod agent;
mod api;

mod reply;
mod genai;
mod classifier;
mod guard;
mod limits;
mod llm;
mod telemetry;
mod tools;
mod worker;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let provider = telemetry::init()?;

    let eval_key = coworker_core::eval::EvalKey::from_env()?;
    let llm = llm::Llm::from_env()?;
    tracing::info!(provider = llm.provider_name(), model = %llm.model(), "LLM backend configured");
    // Load the injection classifier now, not on the first request (ADR 0008).
    let _ = classifier::global();

    // ROLE=worker: take jobs from the queue (phase 3, ADR 0009). Otherwise serve the API.
    if std::env::var("ROLE").as_deref() == Ok("worker") {
        let result = tokio::select! {
            r = worker::run(llm) => r,
            _ = shutdown_signal() => Ok(()),
        };
        let _ = tokio::task::spawn_blocking(move || provider.shutdown()).await;
        return result;
    }

    let configs = coworker_core::config_store::Configs::from_env().await?;
    // Audit events (ADR 0013): intake refusals and guard verdicts. Off without NATS.
    coworker_core::audit::init(if std::env::var("NATS_URL").map(|v| v.is_empty()).unwrap_or(true) { None } else { Some(coworker_core::queue::connect().await?) });
    let app = api::router(api::AppState::new(llm, eval_key).with_configs(configs));
    let addr = std::env::var("LISTEN_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!(%addr, "coworker-agent listening");

    axum::serve(listener, app).with_graceful_shutdown(shutdown_signal()).await?;

    // Flush buffered spans. The OTLP HTTP client is blocking, so do it off the async runtime.
    let flushed = tokio::task::spawn_blocking(move || provider.shutdown()).await?;
    if let Err(e) = flushed {
        eprintln!("telemetry shutdown failed: {e}");
    }
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
