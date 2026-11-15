//! From a post to a queued job: the bot's WebSocket, the filter, the intake span, the job on
//! `RUNS`, ⏳ on the post.

use crate::Connector;
use crate::filter::{self, Incoming, JobSource};
use crate::mattermost::{Bot, Mattermost};
use coworker_core::config::{CoworkerConfig, Status};
use coworker_core::queue::{self, Job, JobState, JobStatus, async_nats};
use futures::{SinkExt, StreamExt};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tracing::Instrument;
use tracing_opentelemetry::OpenTelemetrySpanExt;

pub(crate) const HOURGLASS: &str = "hourglass_flowing_sand";
/// How long after queueing the job ⏳ is added (see [`add_hourglass_later`]).
const HOURGLASS_DELAY: Duration = Duration::from_millis(1500);

impl Connector {
    /// One WebSocket for one bot, reconnecting forever. Catches up after every (re)connect.
    pub(crate) async fn listen(self: Arc<Self>, bot: Arc<Bot>) {
        loop {
            if let Err(e) = self.listen_once(&bot).await {
                tracing::warn!(coworker = %bot.coworker, error = %e, "WebSocket connect failed");
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    async fn listen_once(&self, bot: &Bot) -> anyhow::Result<()> {
        let (mut ws, _) = tokio_tungstenite::connect_async(self.mm.websocket_url()).await?;
        let auth = json!({ "seq": 1, "action": "authentication_challenge", "data": { "token": bot.token } });
        ws.send(WsMessage::Text(auth.to_string())).await?;
        tracing::info!(coworker = %bot.coworker, "WebSocket connected");
        // Anything posted while we were away (cursor per bot and channel).
        if let Err(e) = self.catch_up(bot).await {
            tracing::warn!(coworker = %bot.coworker, error = %e, "catch-up failed; will retry on the next connect");
        }
        while let Some(Ok(msg)) = ws.next().await {
            match msg {
                WsMessage::Text(t) => {
                    if let Some(post) = Incoming::from_event(&t) {
                        self.on_post(bot, post).await;
                    }
                }
                WsMessage::Close(_) => break,
                _ => {}
            }
        }
        tracing::warn!(coworker = %bot.coworker, "WebSocket closed; reconnecting");
        Ok(())
    }

    pub(crate) async fn on_post(&self, bot: &Bot, post: Incoming) {
        if post.in_off_limits_channel() && post.addresses(&bot.user_id, &bot.username) {
            return drop_off_limits(bot, &post).await;
        }
        let Some(source) = filter::source_of(&post, &bot.user_id, &bot.username) else { return };
        // A paused coworker creates no jobs (ADR 0010); it says so in the thread instead.
        match self.configs.current(&bot.coworker).await {
            Ok(Some(cfg)) if cfg.status == Status::Paused => return self.answer_paused(bot, &post, &cfg).await,
            Ok(Some(cfg)) if cfg.status == Status::Deleted => return,
            _ => {}
        }
        let mut job = new_job(bot, &post, source);
        let span = intake_span(bot, &post, source, &job);
        job.traceparent = span.in_scope(coworker_core::telemetry::current_traceparent);
        self.queue_job(bot, job).instrument(span).await;
    }

    async fn answer_paused(&self, bot: &Bot, post: &Incoming, cfg: &CoworkerConfig) {
        if let Err(e) = self.mm.post(bot, &post.post.channel_id, post.thread_root(), &filter::paused_note(cfg)).await {
            tracing::warn!(coworker = %bot.coworker, error = %e, "couldn't post the paused note");
        }
        tracing::info!(coworker = %bot.coworker, post = %post.post.id, "coworker is paused; posted the note instead of a job");
        self.advance_cursor(bot, &post.post.channel_id, post.post.create_at).await;
    }

    /// Publishes the job (inside the intake span), adds ⏳ and moves the cursor.
    async fn queue_job(&self, bot: &Bot, job: Job) {
        self.save_status_if_new(&job).await;
        match self.publish(&job).await {
            Ok(true) => {
                tracing::Span::current().set_attribute("coworker.duplicate", true);
                tracing::info!(job = %job.job_id, "duplicate post event; job already queued");
            }
            Ok(false) => {
                tracing::info!(job = %job.job_id, source = %job.source, "job queued");
                tokio::spawn(add_hourglass_later(self.mm.clone(), bot.clone(), job.post_id.clone()));
            }
            Err(e) => {
                tracing::error!(job = %job.job_id, error = %e, "couldn't queue the job; the cursor stays, catch-up retries");
                return;
            }
        }
        // The cursor moves only after NATS confirmed the job (ADR 0009).
        self.advance_cursor(bot, &job.channel_id, job.created_at_ms).await;
    }

    /// Status first (only if new), so a fast worker never sees a job without one. An existing
    /// status is never overwritten: if it can't be read, it is left alone (the worker treats a
    /// missing status as queued).
    async fn save_status_if_new(&self, job: &Job) {
        match queue::try_get_status(&self.status, &job.job_id).await {
            Ok(None) => {}
            Ok(Some(_)) => return,
            Err(e) => {
                tracing::warn!(job = %job.job_id, error = %e, "can't read job-status; not writing one");
                return;
            }
        }
        let st = JobStatus {
            state: Some(JobState::Queued),
            coworker: job.coworker.clone(),
            channel_id: job.channel_id.clone(),
            root_id: job.root_id.clone(),
            post_id: job.post_id.clone(),
            queued_ms: queue::now_ms(),
            updated_ms: queue::now_ms(),
            ..Default::default()
        };
        queue::put_status(&self.status, &job.job_id, &st).await;
    }

    /// Publishes the job with its id as the message id, and waits for NATS to confirm it.
    /// True if NATS had it already (a repeated post event).
    async fn publish(&self, job: &Job) -> anyhow::Result<bool> {
        let mut headers = async_nats::HeaderMap::new();
        headers.insert("Nats-Msg-Id", job.job_id.as_str());
        let ack = self.js.publish_with_headers(job.subject(), headers, serde_json::to_vec(job)?.into()).await?.await?;
        Ok(ack.duplicate)
    }
}

fn new_job(bot: &Bot, post: &Incoming, source: JobSource) -> Job {
    let post_id = &post.post.id;
    Job {
        job_id: Job::id(post_id, &bot.coworker),
        post_id: post_id.into(),
        coworker: bot.coworker.clone(),
        source: source.as_str().into(),
        channel_id: post.post.channel_id.clone(),
        root_id: post.thread_root().into(),
        created_at_ms: post.post.create_at,
        traceparent: None,
    }
}

/// The question's trace starts here; the job carries it to the worker (and the reply back).
fn intake_span(bot: &Bot, post: &Incoming, source: JobSource, job: &Job) -> tracing::Span {
    let source = source.as_str();
    let span = tracing::info_span!("connector intake", otel.name = %format!("connector intake {source}"), otel.kind = "consumer");
    span.set_attribute("coworker.id", bot.coworker.clone());
    span.set_attribute("coworker.source", source);
    span.set_attribute("coworker.post_id", job.post_id.clone());
    span.set_attribute("coworker.channel", post.channel_name.clone());
    coworker_core::telemetry::record_io(
        &span,
        &json!({ "post_id": job.post_id, "channel": post.channel_name, "channel_type": post.channel_type, "source": source, "message": post.post.message, "root_id": post.post.root_id }),
        &json!({ "job_id": job.job_id, "subject": job.subject() }),
    );
    span
}

/// A post in an off-limits channel that would have been a job: dropped, and on the record
/// (ADR 0006 layer 2, ADR 0013). The bot shouldn't even be in such a channel.
async fn drop_off_limits(bot: &Bot, post: &Incoming) {
    let mut ev = coworker_core::audit::AuditEvent::new("connector", "intake_dropped");
    ev.post_id = Some(post.post.id.clone());
    ev.coworker = Some(bot.coworker.clone());
    ev.resource_system = Some("mattermost".into());
    ev.resource_id = Some(post.channel_name.clone());
    ev.outcome = Some("refused".into());
    ev.reason = Some(coworker_core::offlimits::refusal("The channel", &format!("#{}", post.channel_name)));
    ev.detail = json!({ "user_id": post.post.user_id });
    coworker_core::audit::publish_logged(ev).await;
    tracing::warn!(coworker = %bot.coworker, channel = %post.channel_name, "post in an off-limits channel dropped");
}

/// ⏳ a moment after queueing. Added at once, it often reaches the asker's web app before the app
/// has the post's id back from its own send, and the app drops a reaction for a post it doesn't
/// know yet: the asker never saw ⏳.
async fn add_hourglass_later(mm: Mattermost, bot: Bot, post_id: String) {
    tokio::time::sleep(HOURGLASS_DELAY).await;
    if let Err(e) = mm.react(&bot, &post_id, HOURGLASS).await {
        tracing::warn!(error = %e, "couldn't add the ⏳ reaction");
    }
}
