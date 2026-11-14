//! Agent worker (ADR 0009, docs/tickets/P3-02): takes jobs from the `RUNS` stream, runs the
//! coworker and publishes the reply to `REPLIES` for the connector to post. Stateless: run as
//! many as needed (`docker compose up --scale agent-worker=3`); any worker takes any job.
//!
//! A worker holds no keys to Foo's systems. It gets a run token per job by sending the run token
//! service only the post id; the service reads who asked, where and what from Mattermost. It
//! proves it is one of the platform's workers with one Keycloak login shared by the pool
//! (client `coworker-worker`, client credentials; ADR 0010).
//!
//! When something goes wrong:
//!   unavailable  gateway, token service or model down: the job goes back (delayed) and this
//!                worker pauses fetching for a while; not counted as a failure of the job
//!   refused      403/404/409 from the token service: post the refusal (if any), drop the job
//!   failed       anything else: count it; after 3, post the fallback reply and drop the job

use crate::agent;
use crate::llm::{Llm, Message};
use crate::tools::{Gateway, gateway_registry};
use async_nats::jetstream::{self, AckKind, consumer::PullConsumer};
use coworker_core::config_store::Configs;
use coworker_core::context::RunContext;
use coworker_core::queue::{self, Job, JobStatus, Reply, async_nats};
use futures::StreamExt;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, Semaphore};
use tracing::Instrument;
use tracing_opentelemetry::OpenTelemetrySpanExt;

/// How long a job waits before it comes back after an outage, and how long the worker pauses.
const RETRY_DELAY: Duration = Duration::from_secs(30);
/// Keep-alive interval while a run is going (the consumer's ack_wait is 60 s).
const KEEP_ALIVE: Duration = Duration::from_secs(30);

enum Outcome {
    /// The answer, and the ids of proposed writes to show approval cards for.
    Answered(String, Vec<String>),
    /// A refusal to post, or None (already answered, post gone): drop the job.
    Refused(Option<String>),
    Unavailable(String),
    Failed(String),
}

struct Worker {
    llm: Llm,
    http: reqwest::Client,
    gateway: String,
    login: KeycloakLogin,
    js: jetstream::Context,
    /// Plain NATS, for progress steps (ADR 0016).
    nats: async_nats::Client,
    status: async_nats::jetstream::kv::Store,
    configs: Configs,
    /// Fetching pauses until then (circuit breaker after an outage).
    paused_until: Mutex<Option<Instant>>,
}

pub async fn run(llm: Llm) -> anyhow::Result<()> {
    let gateway = std::env::var("GATEWAY_URL").map_err(|_| anyhow::anyhow!("GATEWAY_URL is required for a worker"))?.trim_end_matches('/').to_string();
    let login = KeycloakLogin::from_env()?;
    let nats = queue::connect_client().await?;
    let js = jetstream::new(nats.clone());
    queue::setup(&js).await?;
    let status = js.get_key_value(queue::JOB_STATUS).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    let consumer: PullConsumer = js.get_stream(queue::RUNS).await.map_err(|e| anyhow::anyhow!("{e}"))?.get_consumer(queue::WORKERS).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    let parallel = std::env::var("WORKER_PARALLEL_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(2usize).max(1);
    let http = reqwest::Client::builder().timeout(Duration::from_secs(90)).build()?;
    let configs = Configs::open(&js).await?;
    coworker_core::audit::init(Some(js.clone()));
    let w = Arc::new(Worker { llm, http, gateway, login, js, nats, status, configs, paused_until: Mutex::new(None) });
    let slots = Arc::new(Semaphore::new(parallel));
    tracing::info!(parallel, "agent worker taking jobs");
    loop {
        if let Some(until) = *w.paused_until.lock().await {
            if Instant::now() < until {
                tokio::time::sleep(until - Instant::now()).await;
            }
        }
        let slot = slots.clone().acquire_owned().await?;
        let mut batch = match consumer.fetch().max_messages(1).expires(Duration::from_secs(10)).messages().await {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!(error = %e, "fetching from RUNS failed; retrying");
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
        };
        match batch.next().await {
            Some(Ok(msg)) => {
                let w = w.clone();
                tokio::spawn(async move {
                    w.handle(msg).await;
                    drop(slot);
                });
            }
            Some(Err(e)) => tracing::warn!(error = %e, "bad message from RUNS"),
            None => {}
        }
    }
}

impl Worker {
    async fn handle(self: Arc<Self>, msg: jetstream::Message) {
        let msg = Arc::new(msg);
        let job: Job = match serde_json::from_slice(&msg.payload) {
            Ok(j) => j,
            Err(e) => {
                tracing::error!(error = %e, "unreadable job; dropping it");
                let _ = msg.ack_with(AckKind::Term).await;
                return;
            }
        };
        // One span per job, in the question's trace (started by the connector's intake span).
        let span = tracing::info_span!("worker job", otel.name = %format!("worker job {}", job.coworker), otel.kind = "consumer");
        let _ = span.set_parent(coworker_core::telemetry::parent_from(job.traceparent.as_deref()));
        span.set_attribute("coworker.job_id", job.job_id.clone());
        span.set_attribute("coworker.source", job.source.clone());
        span.set_attribute("messaging.delivery_count", msg.info().map(|i| i.delivered).unwrap_or(1));
        self.run_job(job, msg).instrument(span).await;
    }

    async fn run_job(self: Arc<Self>, job: Job, msg: Arc<jetstream::Message>) {
        let mut st = queue::get_status(&self.status, &job.job_id).await;
        if st.state == "done" {
            // Already answered (a redelivery after the reply was published).
            let _ = msg.ack().await;
            return;
        }
        fill(&mut st, &job);
        if queue::now_ms() - job.created_at_ms > queue::MAX_JOB_AGE_MS {
            self.reply(&job, "expired", "Sorry, I couldn't get to this. Please ask again.").await;
            st.state = "expired".into();
            self.save(&job, &mut st).await;
            let _ = msg.ack_with(AckKind::Term).await;
            return;
        }
        st.state = "running".into();
        self.save(&job, &mut st).await;
        let delivered = msg.info().map(|i| i.delivered).unwrap_or(1);
        tracing::info!(job = %job.job_id, source = %job.source, delivered, "job taken");

        // Keep the job while the run goes on (otherwise it is redelivered after ack_wait).
        let keep = msg.clone();
        let keep_alive = tokio::spawn(async move {
            loop {
                tokio::time::sleep(KEEP_ALIVE).await;
                let _ = keep.ack_with(AckKind::Progress).await;
            }
        });
        let outcome = self.process(&job).await;
        keep_alive.abort();
        let (kind, text) = match &outcome {
            Outcome::Answered(t, _) => ("answered", Some(t.clone())),
            Outcome::Refused(t) => ("refused", t.clone()),
            Outcome::Unavailable(w) => ("unavailable: the job waits", Some(w.clone())),
            Outcome::Failed(w) => ("failed", Some(w.clone())),
        };
        coworker_core::telemetry::record_io(&tracing::Span::current(), &serde_json::to_value(&job).unwrap_or_default(), &serde_json::json!({ "outcome": kind, "reply_or_reason": text }));

        match outcome {
            Outcome::Answered(text, proposals) => {
                if self.reply_with(&job, "answer", &text, proposals).await {
                    tracing::info!(job = %job.job_id, "answered");
                    st.state = "done".into();
                    self.save(&job, &mut st).await;
                    let _ = msg.double_ack().await;
                } else {
                    // The reply couldn't be stored: hand the job back rather than lose the answer.
                    st.state = "queued".into();
                    self.save(&job, &mut st).await;
                    let _ = msg.ack_with(AckKind::Nak(Some(RETRY_DELAY))).await;
                }
            }
            Outcome::Refused(text) => {
                if let Some(t) = text {
                    self.reply(&job, "refusal", &t).await;
                }
                st.state = "done".into();
                self.save(&job, &mut st).await;
                let _ = msg.ack_with(AckKind::Term).await;
            }
            Outcome::Unavailable(why) => {
                tracing::warn!(job = %job.job_id, why, "something the run needs is unavailable; the job waits");
                *self.paused_until.lock().await = Some(Instant::now() + RETRY_DELAY);
                st.state = "queued".into();
                self.save(&job, &mut st).await;
                let _ = msg.ack_with(AckKind::Nak(Some(RETRY_DELAY))).await;
            }
            Outcome::Failed(why) => {
                st.failures += 1;
                tracing::error!(job = %job.job_id, failures = st.failures, why, "run failed");
                if st.failures >= queue::MAX_FAILURES {
                    self.reply(&job, "fallback", "Sorry, I couldn't put together an answer this time. Please try again later, or ask a colleague.").await;
                    st.state = "failed".into();
                    self.save(&job, &mut st).await;
                    let _ = msg.ack_with(AckKind::Term).await;
                } else {
                    st.state = "queued".into();
                    self.save(&job, &mut st).await;
                    let _ = msg.ack_with(AckKind::Nak(Some(RETRY_DELAY))).await;
                }
            }
        }
    }

    async fn process(&self, job: &Job) -> Outcome {
        // The worker pool's Keycloak token (cached for its 5 minutes).
        let login = match self.login.token(&self.http).await {
            Ok(t) => t,
            Err(e) => return Outcome::Unavailable(format!("Keycloak: {e}")),
        };
        // The run token, from the post (ADR 0001, 0009): the worker names no person.
        let resp = match self
            .http
            .post(format!("{}/tokens", self.gateway))
            .bearer_auth(&login)
            .header("traceparent", coworker_core::telemetry::current_traceparent().unwrap_or_default())
            .json(&serde_json::json!({ "post_id": job.post_id, "coworker": job.coworker, "job_id": job.job_id }))
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => return Outcome::Unavailable(format!("token service unreachable: {e}")),
        };
        let code = resp.status().as_u16();
        let body: serde_json::Value = resp.json().await.unwrap_or_default();
        let error = body["error"].as_str().unwrap_or("unknown").to_string();
        match code {
            200 => {}
            // Our Keycloak token was refused: drop it, so the retry logs in again.
            401 => {
                self.login.forget().await;
                return Outcome::Unavailable(format!("token service refused the worker login: {error}"));
            }
            403 => return Outcome::Refused(Some(format!("I can't help with this one: {error}."))),
            404 | 409 => return Outcome::Refused(None),
            c if c >= 500 => return Outcome::Unavailable(format!("token service: {c} {error}")),
            c => return Outcome::Failed(format!("token service: {c} {error}")),
        }
        // The config version the token was issued for: the run uses exactly that one.
        let version = body["config_version"].as_u64().map(|v| v as u32);
        let cfg = match self.configs.get(&job.coworker, version).await {
            Ok(Some(c)) => c,
            Ok(None) => return Outcome::Refused(None),
            Err(e) => return Outcome::Unavailable(format!("config store: {e}")),
        };
        let token = body["token"].as_str().unwrap_or_default().to_string();
        let question = body["question"].as_str().unwrap_or_default().to_string();
        let ctx = RunContext { coworker: cfg.id.clone(), requester: body["requester"].as_str().map(str::to_string), channel: body["channel"].as_str().map(str::to_string), config_version: None };
        let gw = Gateway::new(self.http.clone(), format!("{}/mcp", self.gateway), token, coworker_core::telemetry::current_traceparent());
        let tools = match gateway_registry(gw.clone()).await {
            Ok(t) => t,
            Err(e) => return Outcome::Unavailable(format!("gateway: {e}")),
        };
        // The thread so far (ADR 0011), read from Mattermost by the token service, as one labelled
        // message before the question. Never instructions, never earlier tool results.
        let thread: coworker_core::thread::Thread = serde_json::from_value(body["thread"].clone()).unwrap_or_default();
        let mut messages = Vec::new();
        if let Some(t) = coworker_core::thread::message(&thread) {
            messages.push(Message::text("user", t));
        }
        messages.push(Message::text("user", question));
        let (progress, publishing) = self.progress(job);
        let report = move |label: &'static str| {
            let _ = progress.send(label);
        };
        let result = agent::run(&self.llm, &cfg, &tools, &ctx, messages, Some(&job.root_id), tracing::Span::current().context(), Some(&report)).await;
        drop(report);
        // Steps before the reply: the publisher has sent them all once its channel is closed.
        let _ = tokio::time::timeout(Duration::from_secs(1), publishing).await;
        match result {
            // A tool call the audit log couldn't record wasn't made (ADR 0013): try the job later.
            Ok(_) if gw.audit_failed() => Outcome::Unavailable("the audit log is unavailable".into()),
            Ok(run) => {
                let mut who = coworker_core::audit::AuditEvent::new("agent", "run");
                who.run_id = body["run_id"].as_str().map(str::to_string);
                who.trace_id = Some(run.report.trace_id.clone()).filter(|t| !t.is_empty());
                who.post_id = Some(job.post_id.clone());
                who.job_id = Some(job.job_id.clone());
                who.requester = ctx.requester.clone();
                who.coworker = Some(cfg.id.clone());
                who.config_version = Some(cfg.config_version as i32);
                who.audience = ctx.channel.clone();
                crate::guard::audit_verdicts(&run.report.guardrails, &who).await;
                let proposals = run.report.proposed_actions.iter().filter_map(|p| p["proposal_id"].as_str().map(str::to_string)).collect();
                Outcome::Answered(run.answer, proposals)
            }
            Err(e) => {
                let why = e.to_string();
                // A model server that is down or overloaded is an outage, not a broken job.
                let lower = why.to_lowercase();
                if ["error sending request", "connection refused", "connect", "503", "502"].iter().any(|p| lower.contains(p)) {
                    Outcome::Unavailable(why)
                } else {
                    Outcome::Failed(why)
                }
            }
        }
    }

    /// Where a run's steps go (ADR 0016): a channel, and a task that publishes them in order to
    /// `progress.<coworker>` on core NATS. Fire and forget: a failed publish is logged at debug
    /// level and never slows or fails the run. The task ends when the sender is dropped.
    fn progress(&self, job: &Job) -> (tokio::sync::mpsc::UnboundedSender<&'static str>, tokio::task::JoinHandle<()>) {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<&'static str>();
        let (nats, job_id, coworker) = (self.nats.clone(), job.job_id.clone(), job.coworker.clone());
        let task = tokio::spawn(async move {
            let mut seq = 0u32;
            while let Some(label) = rx.recv().await {
                // Steps that came in while the last one was being sent: only the latest counts.
                let mut label = label;
                while let Ok(newer) = rx.try_recv() {
                    label = newer;
                    seq += 1;
                }
                seq += 1;
                let step = coworker_core::progress::Step { job_id: job_id.clone(), coworker: coworker.clone(), label: label.into(), seq, at_ms: queue::now_ms() };
                if let Err(e) = nats.publish(step.subject(), serde_json::to_vec(&step).unwrap_or_default().into()).await {
                    tracing::debug!(job = %job_id, error = %e, "couldn't publish a progress step");
                }
            }
            let _ = nats.flush().await;
        });
        (tx, task)
    }

    /// Publishes a reply to REPLIES with the job id as message id, so it is stored once.
    async fn reply(&self, job: &Job, kind: &str, message: &str) -> bool {
        self.reply_with(job, kind, message, Vec::new()).await
    }

    /// A reply with approval cards for these proposals (phase 5).
    async fn reply_with(&self, job: &Job, kind: &str, message: &str, proposals: Vec<String>) -> bool {
        let r = Reply {
            job_id: job.job_id.clone(),
            coworker: job.coworker.clone(),
            post_id: job.post_id.clone(),
            channel_id: job.channel_id.clone(),
            root_id: job.root_id.clone(),
            message: message.to_string(),
            kind: kind.into(),
            traceparent: coworker_core::telemetry::current_traceparent(),
            proposals,
        };
        let mut headers = async_nats::HeaderMap::new();
        headers.insert("Nats-Msg-Id", job.job_id.as_str());
        match self.js.publish_with_headers(r.subject(), headers, serde_json::to_vec(&r).unwrap_or_default().into()).await {
            Ok(ack) => ack.await.is_ok(),
            Err(e) => {
                tracing::error!(job = %job.job_id, error = %e, "couldn't publish the reply");
                false
            }
        }
    }

    async fn save(&self, job: &Job, st: &mut JobStatus) {
        st.updated_ms = queue::now_ms();
        queue::put_status(&self.status, &job.job_id, st).await;
    }
}

fn fill(st: &mut JobStatus, job: &Job) {
    st.coworker = job.coworker.clone();
    st.channel_id = job.channel_id.clone();
    st.root_id = job.root_id.clone();
    st.post_id = job.post_id.clone();
    if st.queued_ms == 0 {
        st.queued_ms = queue::now_ms();
    }
}

/// The worker pool's Keycloak login (ADR 0010): client credentials for `coworker-worker`.
struct KeycloakLogin {
    token_url: String,
    client_id: String,
    secret: String,
    cached: Mutex<Option<(String, Instant)>>,
}

impl KeycloakLogin {
    fn from_env() -> anyhow::Result<Self> {
        let need = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty()).ok_or_else(|| anyhow::anyhow!("{k} is required for a worker"));
        Ok(KeycloakLogin {
            token_url: format!("{}/protocol/openid-connect/token", need("KEYCLOAK_ISSUER")?.trim_end_matches('/')),
            client_id: std::env::var("WORKER_CLIENT_ID").unwrap_or_else(|_| "coworker-worker".into()),
            secret: need("WORKER_CLIENT_SECRET")?,
            cached: Mutex::new(None),
        })
    }

    /// A valid access token: the cached one, or a new one when it has less than 30 s left.
    async fn token(&self, http: &reqwest::Client) -> anyhow::Result<String> {
        let mut cached = self.cached.lock().await;
        if let Some((t, until)) = cached.as_ref() {
            if Instant::now() < *until {
                return Ok(t.clone());
            }
        }
        let resp = http
            .post(&self.token_url)
            .form(&[("grant_type", "client_credentials"), ("client_id", self.client_id.as_str()), ("client_secret", self.secret.as_str())])
            .send()
            .await?;
        if !resp.status().is_success() {
            anyhow::bail!("login as {} refused: {}", self.client_id, resp.status());
        }
        let body: serde_json::Value = resp.json().await?;
        let token = body["access_token"].as_str().ok_or_else(|| anyhow::anyhow!("no access_token"))?.to_string();
        let lifetime = body["expires_in"].as_u64().unwrap_or(300).saturating_sub(30);
        *cached = Some((token.clone(), Instant::now() + Duration::from_secs(lifetime)));
        tracing::info!(client = %self.client_id, valid_secs = lifetime, "logged in to Keycloak");
        Ok(token)
    }

    async fn forget(&self) {
        *self.cached.lock().await = None;
    }
}
