//! Answers from `REPLIES` into their threads, approval cards, and the "I'm delayed" note.

use anyhow::Context;
use crate::intake::HOURGLASS;
use crate::mattermost::Bot;
use crate::{Connector, until_ok};
use coworker_core::queue::{self, JobState, JobStatus, Proposal, Reply, async_nats};
use async_nats::jetstream::AckKind;
use async_nats::jetstream::consumer::{PullConsumer, pull};
use futures::StreamExt;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tracing::Instrument;
use tracing_opentelemetry::OpenTelemetrySpanExt;

const DONE: &str = "white_check_mark";
const DELAYED_NOTE: &str = "I'm delayed, but I have your question. I'll answer here as soon as I can.";

impl Connector {
    /// Posts answers from REPLIES in their threads. A reply waits in the stream while Mattermost
    /// is down; `replied` in job-status stops a redelivered reply from being posted twice.
    pub(crate) async fn post_replies(self: Arc<Self>) {
        let consumer = until_ok("REPLIES consumer not ready", || self.replies_consumer()).await;
        loop {
            let Ok(mut msgs) = consumer.fetch().max_messages(10).expires(Duration::from_secs(5)).messages().await else {
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            };
            while let Some(Ok(msg)) = msgs.next().await {
                let ack = self.deliver(&msg.payload).await;
                let _ = msg.ack_with(ack).await;
            }
        }
    }

    async fn replies_consumer(&self) -> anyhow::Result<PullConsumer> {
        let stream = self.js.get_stream(queue::REPLIES).await.context("opening the REPLIES stream")?;
        let config = pull::Config { durable_name: Some(queue::POSTER.into()), ack_wait: Duration::from_secs(30), ..Default::default() };
        stream.get_or_create_consumer(queue::POSTER, config).await.context("opening the poster consumer")
    }

    /// Posts one reply and everything that goes with it; how to ack the message.
    async fn deliver(&self, payload: &[u8]) -> AckKind {
        let Ok(reply) = serde_json::from_slice::<Reply>(payload) else { return AckKind::Term };
        let Some(bot) = self.bot(&reply.coworker).await else { return AckKind::Term };
        let mut st = match self.status_of(&reply).await {
            Ok(st) if st.replied => return AckKind::Ack,
            Ok(st) => st,
            Err(wait) => return wait,
        };
        if let Err(e) = self.post_reply(&bot, &reply).await {
            tracing::warn!(job = %reply.job_id, error = %e, "couldn't post the reply; it waits in REPLIES");
            return AckKind::Nak(Some(Duration::from_secs(10)));
        }
        self.after_reply(&bot, &reply, &mut st).await;
        tracing::info!(job = %reply.job_id, kind = %reply.kind, "reply posted");
        AckKind::Ack
    }

    /// The job's status. One that can't be read might say "replied": the reply waits (Err)
    /// rather than be posted twice.
    async fn status_of(&self, reply: &Reply) -> Result<JobStatus, AckKind> {
        queue::try_get_status(&self.status, &reply.job_id).await.map(Option::unwrap_or_default).map_err(|e| {
            tracing::warn!(job = %reply.job_id, error = %e, "can't read job-status; the reply waits");
            AckKind::Nak(Some(Duration::from_secs(10)))
        })
    }

    /// What follows a posted reply: approval cards for the writes the run proposed (phase 5),
    /// the progress post removed (after, so the thread is never empty), the job marked replied,
    /// and ⏳ turned into ✅.
    async fn after_reply(&self, bot: &Bot, reply: &Reply, st: &mut JobStatus) {
        for id in &reply.proposals {
            self.post_card(bot, reply, id).await;
        }
        self.end_progress(bot, &reply.job_id).await;
        st.replied = true;
        st.updated_ms = queue::now_ms();
        queue::put_status(&self.status, &reply.job_id, st).await;
        self.mark_answered(bot, &reply.post_id).await;
    }

    /// Posts the reply, in the question's trace (the reply carries the worker's span).
    async fn post_reply(&self, bot: &Bot, reply: &Reply) -> anyhow::Result<()> {
        let span = tracing::info_span!("connector post reply", otel.name = "connector post reply", otel.kind = "producer");
        let _ = span.set_parent(coworker_core::telemetry::parent_from(reply.traceparent.as_deref()));
        span.set_attribute("coworker.job_id", reply.job_id.clone());
        span.set_attribute("coworker.reply.kind", reply.kind.clone());
        let posted = self.mm.post(bot, &reply.channel_id, &reply.root_id, &reply.message).instrument(span.clone()).await;
        span.set_attribute("coworker.posted", posted.is_ok());
        coworker_core::telemetry::record_io(
            &span,
            &json!({ "job_id": reply.job_id, "kind": reply.kind, "channel_id": reply.channel_id, "root_id": reply.root_id, "message": reply.message }),
            &match &posted {
                Ok(p) => json!({ "posted": true, "post_id": p["id"] }),
                Err(e) => json!({ "posted": false, "error": e.to_string() }),
            },
        );
        posted.map(drop)
    }

    /// ⏳ becomes ✅ on the question.
    async fn mark_answered(&self, bot: &Bot, post_id: &str) {
        if post_id.is_empty() {
            return;
        }
        let _ = self.mm.unreact(bot, post_id, HOURGLASS).await;
        let _ = self.mm.react(bot, post_id, DONE).await;
    }

    /// An approval card: the draft, and Approve / Reject buttons that Mattermost sends to the
    /// gateway, which checks that the clicker is the person who asked (ADR 0001).
    async fn post_card(&self, bot: &Bot, reply: &Reply, id: &str) {
        let Ok(store) = self.js.get_key_value(queue::PROPOSALS).await else { return };
        let Some(p) = store.get(id).await.ok().flatten().and_then(|b| serde_json::from_slice::<Proposal>(&b).ok()) else {
            tracing::warn!(proposal = id, "no such proposal; no card");
            return;
        };
        let body = json!({ "channel_id": reply.channel_id, "root_id": reply.root_id, "message": p.card_text(), "props": card_buttons(&p, &self.approvals_url) });
        match self.mm.send(bot, reqwest::Method::POST, "/api/v4/posts", Some(body)).await {
            Ok(_) => tracing::info!(proposal = id, "approval card posted"),
            Err(e) => tracing::warn!(proposal = id, error = %e, "couldn't post the approval card"),
        }
    }

    /// One "I'm delayed" note in the thread of a job still queued after 3 minutes.
    pub(crate) async fn watch_delays(self: Arc<Self>) {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let Ok(mut keys) = self.status.keys().await else { continue };
            while let Some(Ok(key)) = keys.next().await {
                self.note_if_delayed(&key).await;
            }
        }
    }

    async fn note_if_delayed(&self, key: &str) {
        let Ok(Some(bytes)) = self.status.get(key).await else { return };
        let Ok(mut st) = serde_json::from_slice::<JobStatus>(&bytes) else { return };
        if !st.is(JobState::Queued) || st.delayed_noted || queue::now_ms() - st.queued_ms < queue::DELAYED_NOTE_AFTER_MS {
            return;
        }
        let Some(bot) = self.bot(&st.coworker).await else { return };
        if self.mm.post(&bot, &st.channel_id, &st.root_id, DELAYED_NOTE).await.is_ok() {
            st.delayed_noted = true;
            let _ = self.status.put(key, serde_json::to_vec(&st).unwrap_or_default().into()).await;
            tracing::info!(key, "posted the delayed note");
        }
    }
}

/// The card's Approve and Reject buttons, which post to the gateway's approvals URL.
fn card_buttons(p: &Proposal, url: &str) -> Value {
    let action = |label: &str, decision: &str, style: &str| json!({ "id": decision, "name": label, "style": style, "integration": { "url": url, "context": { "proposal": p.id, "decision": decision } } });
    json!({ "attachments": [{ "actions": [action("Approve", "approve", "primary"), action("Reject", "reject", "danger")] }] })
}
