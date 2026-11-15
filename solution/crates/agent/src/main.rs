//! coworker-agent: the composition root. Reads the settings once, builds the adapters, and starts
//! one entrance: the OpenAI-compatible API (evals), or with `ROLE=worker` the queue worker
//! (Mattermost). The layers are described in the library (`lib.rs`).

use coworker_agent::adapters::{classifier, llm::Llm};
use coworker_agent::entry::{http, worker};
use coworker_agent::observability::setup;
use coworker_agent::ports::model::ChatModel;
use coworker_agent::settings::Settings;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let settings = Settings::from_env()?;
    let provider = setup::init(&settings.service_name, settings.capture_content)?;

    let llm = Llm::from_settings(&settings.llm)?;
    tracing::info!(provider = llm.provider_name(), model = %llm.model(), "LLM backend configured");
    // Load the injection classifier now, not on the first request (ADR 0008).
    let scorer = classifier::load(&settings.classifier);

    let result = if let Some(w) = &settings.worker {
        tokio::select! {
            r = worker::run(&settings, w, llm, scorer) => r,
            () = shutdown_signal() => Ok(()),
        }
    } else {
        serve(&settings, llm, scorer).await
    };
    setup::shutdown(provider).await;
    result
}

async fn serve(
    settings: &Settings,
    llm: Llm,
    scorer: Option<std::sync::Arc<dyn coworker_agent::ports::injection::InjectionScorer>>,
) -> anyhow::Result<()> {
    let eval_key = coworker_core::eval::EvalKey::from_settings(
        settings.eval_context_key.clone(),
        &settings.platform_env,
    )?;
    // Audit events (ADR 0013) and the config store need NATS; without it, no audit and the seeds.
    let js = match &settings.nats_url {
        Some(url) => Some(coworker_core::queue::connect(url).await?),
        None => None,
    };
    let configs = coworker_core::config_store::Configs::open_or_seeds(js.as_ref()).await?;
    coworker_core::audit::init(js);
    let state = http::AppState::new(llm, scorer, eval_key, settings)?.with_configs(configs);
    let listener = tokio::net::TcpListener::bind(&settings.api.listen_addr).await?;
    tracing::info!(addr = %settings.api.listen_addr, "coworker-agent listening");
    axum::serve(listener, http::router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}
