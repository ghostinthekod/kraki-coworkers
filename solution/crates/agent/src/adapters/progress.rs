//! Progress steps on core NATS (ADR 0016): `progress.<coworker>`, fire and forget. The run
//! numbers the steps; this publishes them in order, and only the latest of any that queue up
//! while one is being sent.

use crate::ports::progress::ProgressStep;
use coworker_core::queue::{self, async_nats};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// A channel the run's sink writes to, and the task that publishes from it. The task ends when
/// the sender is dropped, after flushing.
pub fn publisher(
    nats: async_nats::Client,
    job_id: String,
    coworker: String,
) -> (mpsc::UnboundedSender<ProgressStep>, JoinHandle<()>) {
    let (tx, rx) = mpsc::unbounded_channel::<ProgressStep>();
    let task = tokio::spawn(publish_steps(nats, rx, job_id, coworker));
    (tx, task)
}

/// Publishes steps until the sender is dropped, then flushes.
async fn publish_steps(
    nats: async_nats::Client,
    mut rx: mpsc::UnboundedReceiver<ProgressStep>,
    job_id: String,
    coworker: String,
) {
    while let Some(mut step) = rx.recv().await {
        // Steps that came in while the last one was being sent: only the latest counts.
        while let Ok(newer) = rx.try_recv() {
            step = newer;
        }
        if let Err(e) = publish(&nats, &job_id, &coworker, step).await {
            tracing::debug!(job = %job_id, error = %e, "couldn't publish a progress step");
        }
    }
    let _ = nats.flush().await;
}

async fn publish(
    nats: &async_nats::Client,
    job_id: &str,
    coworker: &str,
    step: ProgressStep,
) -> anyhow::Result<()> {
    let msg = coworker_core::progress::Step {
        job_id: job_id.to_string(),
        coworker: coworker.to_string(),
        label: step.label.into(),
        seq: step.seq,
        at_ms: queue::now_ms(),
    };
    nats.publish(msg.subject(), serde_json::to_vec(&msg)?.into())
        .await?;
    Ok(())
}
