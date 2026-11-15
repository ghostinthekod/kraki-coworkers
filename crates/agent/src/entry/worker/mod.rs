//! The queue worker (ADR 0009, docs/tickets/P3-02): the production entrance. It takes jobs from
//! the `RUNS` stream, runs the coworker and publishes the reply to `REPLIES` for the connector to
//! post. Stateless: run as many as needed (`docker compose up --scale agent-worker=3`); any
//! worker takes any job.
//!
//! A worker holds no keys to Foo's systems. It gets a run token per job by sending the run token
//! service only the post id; the service reads who asked, where and what from Mattermost. It
//! proves it is one of the platform's workers with one Keycloak login shared by the pool
//! (client `coworker-worker`, client credentials; ADR 0010).
//!
//! What happens to a job after each try is decided in [`outcome`].

mod attempt;
mod job;
pub mod outcome;

use crate::adapters::keycloak::KeycloakLogin;
use crate::adapters::llm::Llm;
use crate::domain::limits::Limiter;
use crate::ports::injection::InjectionScorer;
use crate::settings::{Settings, WorkerSettings};
use anyhow::Context;
use async_nats::jetstream::{self, consumer::PullConsumer};
use coworker_core::config_store::Configs;
use coworker_core::queue::{self, async_nats};
use futures::StreamExt;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, Semaphore};

/// How long a job waits before it comes back after an outage, and how long the worker pauses.
const RETRY_DELAY: Duration = Duration::from_secs(30);
/// Keep-alive interval while a run is going (the consumer's ack_wait is 60 s).
const KEEP_ALIVE: Duration = Duration::from_secs(30);

struct Worker {
    llm: Llm,
    scorer: Option<Arc<dyn InjectionScorer>>,
    http: reqwest::Client,
    gateway: String,
    login: KeycloakLogin,
    js: jetstream::Context,
    /// Plain NATS, for progress steps (ADR 0016).
    nats: async_nats::Client,
    status: jetstream::kv::Store,
    configs: Configs,
    /// G1 intake limits (ADR 0008), the same rules as the API's.
    limits: Limiter,
    default_daily_tokens: u64,
    /// Fetching pauses until then (circuit breaker after an outage).
    paused_until: Mutex<Option<Instant>>,
}

pub async fn run(
    settings: &Settings,
    worker: &WorkerSettings,
    llm: Llm,
    scorer: Option<Arc<dyn InjectionScorer>>,
) -> anyhow::Result<()> {
    let (w, consumer) = Worker::connect(settings, worker, llm, scorer).await?;
    tracing::info!(parallel = worker.parallel_runs, "agent worker taking jobs");
    take_jobs(Arc::new(w), &consumer, worker.parallel_runs).await
}

impl Worker {
    /// Connects to NATS (the queue, job status, configs, the audit stream) and returns the worker
    /// and its consumer on `RUNS`.
    async fn connect(
        settings: &Settings,
        worker: &WorkerSettings,
        llm: Llm,
        scorer: Option<Arc<dyn InjectionScorer>>,
    ) -> anyhow::Result<(Self, PullConsumer)> {
        let gateway = settings
            .gateway_url
            .clone()
            .context("GATEWAY_URL is required for a worker")?;
        let nats = queue::connect_client(settings.nats_url()).await?;
        let js = jetstream::new(nats.clone());
        queue::setup(&js, settings.max_runs_in_flight).await?;
        let status = queue::bucket(&js, queue::JOB_STATUS).await?;
        let consumer: PullConsumer = js
            .get_stream(queue::RUNS)
            .await
            .context("opening the RUNS stream")?
            .get_consumer(queue::WORKERS)
            .await
            .map_err(anyhow::Error::from_boxed)
            .context("opening the workers' consumer")?;
        let configs = Configs::open_reader(&js).await?;
        coworker_core::audit::init(Some(js.clone()));
        let w = Worker {
            llm,
            scorer,
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(90))
                .build()?,
            gateway,
            login: KeycloakLogin::new(worker),
            js,
            nats,
            status,
            configs,
            limits: Limiter::new(settings.limits.clone()),
            default_daily_tokens: settings.default_daily_tokens,
            paused_until: Mutex::new(None),
        };
        Ok((w, consumer))
    }

    /// Waits out a pause set after an outage (the circuit breaker).
    async fn wait_out_pause(&self) {
        let pause = *self.paused_until.lock().await;
        if let Some(until) = pause {
            let now = Instant::now();
            if now < until {
                tokio::time::sleep(until - now).await;
            }
        }
    }
}

/// Takes one job at a time per free slot, each in its own task, forever.
async fn take_jobs(
    w: Arc<Worker>,
    consumer: &PullConsumer,
    parallel_runs: usize,
) -> anyhow::Result<()> {
    let slots = Arc::new(Semaphore::new(parallel_runs));
    loop {
        w.wait_out_pause().await;
        let slot = slots.clone().acquire_owned().await?;
        if let Some(msg) = next_job(consumer).await {
            let w = w.clone();
            tokio::spawn(async move {
                w.handle(msg).await;
                drop(slot);
            });
        }
    }
}

/// The next message from `RUNS`, or None after a short wait (nothing queued, or a fetch error).
async fn next_job(consumer: &PullConsumer) -> Option<jetstream::Message> {
    let mut batch = match consumer
        .fetch()
        .max_messages(1)
        .expires(Duration::from_secs(10))
        .messages()
        .await
    {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(error = %e, "fetching from RUNS failed; retrying");
            tokio::time::sleep(Duration::from_secs(2)).await;
            return None;
        }
    };
    match batch.next().await {
        Some(Ok(msg)) => Some(msg),
        Some(Err(e)) => {
            tracing::warn!(error = %e, "bad message from RUNS");
            None
        }
        None => None,
    }
}
