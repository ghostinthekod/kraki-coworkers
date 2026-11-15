//! Storing: a durable consumer on `AUDIT` inserts each event into `audit.event` (as
//! audit_writer, INSERT only) and acknowledges it only after Postgres has it; then the repeat rule
//! runs for events that count towards it.

use crate::{App, alerts, store};
use anyhow::Context;
use async_nats::jetstream::AckKind;
use async_nats::jetstream::consumer::{PullConsumer, pull};
use coworker_core::audit::{self, AuditEvent};
use coworker_core::queue::async_nats;
use futures::StreamExt;
use std::sync::Arc;
use std::time::Duration;

const CONSUMER: &str = "auditor";

/// Stores every event from `AUDIT`; acknowledges only what Postgres has.
pub(crate) async fn run(app: Arc<App>) -> anyhow::Result<()> {
    let consumer = audit_consumer(&app.js).await?;
    let mut stored: u64 = 0;
    loop {
        let mut batch = match consumer.fetch().max_messages(100).expires(Duration::from_secs(5)).messages().await {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!(error = %e, "fetching from AUDIT failed; retrying");
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
        };
        while let Some(Ok(msg)) = batch.next().await {
            let Some(ev) = store_one(&app, &msg).await else { continue };
            stored += 1;
            if stored % 100 == 1 {
                tracing::info!(stored, "audit events stored");
            }
            alert_on(&app, &ev).await;
        }
    }
}

async fn audit_consumer(js: &async_nats::jetstream::Context) -> anyhow::Result<PullConsumer> {
    let stream = js.get_stream(audit::STREAM).await.context("opening the AUDIT stream")?;
    let config = pull::Config { durable_name: Some(CONSUMER.into()), ack_wait: Duration::from_secs(30), max_deliver: -1, ..Default::default() };
    stream.get_or_create_consumer(CONSUMER, config).await.context("opening the auditor consumer")
}

/// Inserts one event and acknowledges it; the stored event, or None.
async fn store_one(app: &App, msg: &async_nats::jetstream::Message) -> Option<AuditEvent> {
    let Ok(ev) = serde_json::from_slice::<AuditEvent>(&msg.payload) else {
        tracing::error!("an audit message that isn't an event; dropped");
        let _ = msg.ack_with(AckKind::Term).await;
        return None;
    };
    if let Err(e) = store::insert(&app.writer, &ev).await {
        // Postgres down, or a missing partition: the event waits in the stream.
        tracing::warn!(error = %e, event = %ev.event, "couldn't store an audit event; it stays in AUDIT");
        let _ = store::ensure_partitions(&app.writer).await;
        let _ = msg.ack_with(AckKind::Nak(Some(Duration::from_secs(5)))).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        return None;
    }
    let _ = msg.ack().await;
    Some(ev)
}

/// The repeat rule, after an event that counts towards it.
async fn alert_on(app: &App, ev: &AuditEvent) {
    if let Some(r) = ev.requester.as_deref().filter(|_| alerts::counts(ev))
        && let Err(e) = alerts::check_repeat(app, r).await
    {
        tracing::warn!(error = %e, "repeat check failed");
    }
}
