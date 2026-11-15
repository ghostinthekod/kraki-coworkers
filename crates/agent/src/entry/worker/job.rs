//! One job: from the queue message to the reply.

use super::outcome::{self, Ack, JobState, Outcome};
use super::{KEEP_ALIVE, RETRY_DELAY, Worker};
use crate::observability::{Parent, current_traceparent, genai, spans};
use async_nats::jetstream::{self, AckKind};
use coworker_core::queue::{self, Job, JobStatus, Reply, async_nats};
use std::sync::Arc;
use std::time::Instant;
use tokio::task::JoinHandle;
use tracing::Instrument;

/// Aborts the task when dropped, so the keep-alive stops however the run ends (a panic included).
struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Worker {
    pub(super) async fn handle(self: Arc<Self>, msg: jetstream::Message) {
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
        let delivered = msg.info().map_or(1, |i| i.delivered);
        let span = spans::job(
            &Parent::from_traceparent(job.traceparent.as_deref()),
            &job.coworker,
            &job.job_id,
            &job.source,
            u64::try_from(delivered).unwrap_or(1),
        );
        self.run_job(job, msg).instrument(span).await;
    }

    async fn run_job(self: Arc<Self>, job: Job, msg: Arc<jetstream::Message>) {
        let Some(mut st) = self.status_to_work_on(&job, &msg).await else {
            return;
        };
        if self.expire_if_too_old(&job, &msg, &mut st).await {
            return;
        }
        self.save(&job, &mut st, JobState::Running).await;
        tracing::info!(job = %job.job_id, source = %job.source, "job taken");
        // G1 counts a job once: a try that got past it is recorded in the job's status.
        let mut admitted = st.admitted;
        let result = {
            let _keep = keep_alive(msg.clone());
            self.process(&job, &mut admitted).await
        };
        st.admitted = admitted;
        log_outcome(&job, &result, st.failures);
        let decision = outcome::decide(result, st.failures, queue::MAX_FAILURES);
        self.apply(&job, &msg, &mut st, decision).await;
    }

    /// The job's status, when the job should run. None when it shouldn't: the status can't be
    /// read (an outage: guessing "none" would reset the failure count, so the job is handed back),
    /// or the job is already answered (a redelivery after the reply was published).
    async fn status_to_work_on(&self, job: &Job, msg: &jetstream::Message) -> Option<JobStatus> {
        let mut st = match queue::try_get_status(&self.status, &job.job_id).await {
            Ok(st) => st.unwrap_or_default(),
            Err(e) => {
                tracing::warn!(job = %job.job_id, error = %e, "job-status unavailable; the job waits");
                let _ = msg.ack_with(AckKind::Nak(Some(RETRY_DELAY))).await;
                return None;
            }
        };
        if st.is(JobState::Done) {
            let _ = msg.ack().await;
            return None;
        }
        fill(&mut st, job);
        Some(st)
    }

    /// A job too old to answer (ADR 0009) gets "please ask again" and is dropped. True when it was.
    async fn expire_if_too_old(
        &self,
        job: &Job,
        msg: &jetstream::Message,
        st: &mut JobStatus,
    ) -> bool {
        if !outcome::expired(job.created_at_ms, queue::now_ms(), queue::MAX_JOB_AGE_MS) {
            return false;
        }
        self.publish(job, "expired", outcome::EXPIRED, Vec::new())
            .await;
        self.save(job, st, JobState::Expired).await;
        let _ = msg.ack_with(AckKind::Term).await;
        true
    }

    /// Carries out a decision: the reply, the failure count, the pause, the status and the ack.
    async fn apply(
        &self,
        job: &Job,
        msg: &jetstream::Message,
        st: &mut JobStatus,
        d: outcome::Decision,
    ) {
        let (ack, state) = match d.reply {
            Some(reply) => self.post(job, reply, d.ack, d.state).await,
            None => (d.ack, d.state),
        };
        if d.count_failure {
            st.failures += 1;
        }
        if d.pause {
            *self.paused_until.lock().await = Some(Instant::now() + RETRY_DELAY);
        }
        self.save(job, st, state).await;
        let _ = match ack {
            Ack::Done => msg.double_ack().await,
            Ack::Term => msg.ack_with(AckKind::Term).await,
            Ack::Retry => msg.ack_with(AckKind::Nak(Some(RETRY_DELAY))).await,
        };
    }

    /// Publishes the reply. An answer that couldn't be stored hands the job back rather than
    /// lose it; returns the ack and state to use.
    async fn post(
        &self,
        job: &Job,
        reply: outcome::ReplyToPost,
        ack: Ack,
        state: JobState,
    ) -> (Ack, JobState) {
        let is_answer = reply.kind == "answer";
        let stored = self
            .publish(job, reply.kind, &reply.text, reply.proposals)
            .await;
        match (is_answer, stored) {
            (true, false) => (Ack::Retry, JobState::Queued),
            (true, true) => {
                tracing::info!(job = %job.job_id, "answered");
                (ack, state)
            }
            _ => (ack, state),
        }
    }

    /// Publishes a reply to REPLIES with the job id as message id, so it is stored once. False
    /// when it wasn't stored.
    async fn publish(&self, job: &Job, kind: &str, message: &str, proposals: Vec<String>) -> bool {
        let r = Reply {
            job_id: job.job_id.clone(),
            coworker: job.coworker.clone(),
            post_id: job.post_id.clone(),
            channel_id: job.channel_id.clone(),
            root_id: job.root_id.clone(),
            message: message.to_string(),
            kind: kind.into(),
            traceparent: current_traceparent(),
            proposals,
        };
        let payload = match serde_json::to_vec(&r) {
            Ok(p) => p,
            Err(e) => {
                tracing::error!(job = %job.job_id, error = %e, "couldn't encode the reply");
                return false;
            }
        };
        let mut headers = async_nats::HeaderMap::new();
        headers.insert("Nats-Msg-Id", job.job_id.as_str());
        match self
            .js
            .publish_with_headers(r.subject(), headers, payload.into())
            .await
        {
            Ok(ack) => ack.await.is_ok(),
            Err(e) => {
                tracing::error!(job = %job.job_id, error = %e, "couldn't publish the reply");
                false
            }
        }
    }

    async fn save(&self, job: &Job, st: &mut JobStatus, state: JobState) {
        st.set(state);
        st.updated_ms = queue::now_ms();
        queue::put_status(&self.status, &job.job_id, st).await;
    }
}

fn fill(st: &mut JobStatus, job: &Job) {
    st.coworker.clone_from(&job.coworker);
    st.channel_id.clone_from(&job.channel_id);
    st.root_id.clone_from(&job.root_id);
    st.post_id.clone_from(&job.post_id);
    if st.queued_ms == 0 {
        st.queued_ms = queue::now_ms();
    }
}

/// Keeps the job while the run goes on (otherwise it is redelivered after the consumer's
/// ack_wait). Stops when dropped, however the run ends.
fn keep_alive(msg: Arc<jetstream::Message>) -> AbortOnDrop {
    AbortOnDrop(tokio::spawn(report_progress_forever(msg)))
}

async fn report_progress_forever(msg: Arc<jetstream::Message>) {
    loop {
        tokio::time::sleep(KEEP_ALIVE).await;
        let _ = msg.ack_with(AckKind::Progress).await;
    }
}

/// The try's outcome on the job span (Langfuse input/output) and in the log.
fn log_outcome(job: &Job, result: &Outcome, failures_before: u32) {
    let (kind, text) = match result {
        Outcome::Answered { text, .. } => ("answered", Some(text.clone())),
        Outcome::Refused(t) => ("refused", t.clone()),
        Outcome::Unavailable(w) => ("unavailable: the job waits", Some(w.clone())),
        Outcome::Failed(w) => ("failed", Some(w.clone())),
    };
    genai::record_io(
        &tracing::Span::current(),
        &serde_json::to_value(job).unwrap_or_default(),
        &serde_json::json!({ "outcome": kind, "reply_or_reason": text }),
    );
    match result {
        Outcome::Unavailable(why) => {
            tracing::warn!(job = %job.job_id, why, "something the run needs is unavailable; the job waits")
        }
        Outcome::Failed(why) => {
            tracing::error!(job = %job.job_id, failures = failures_before + 1, why, "run failed")
        }
        _ => {}
    }
}
