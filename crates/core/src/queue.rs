//! The job queue (ADR 0009): NATS JetStream streams, the workers' consumer and the key-value
//! buckets, plus the messages that travel through them. Shared by the connector, the agent
//! workers and the run token service. `setup` is idempotent: every service runs it at start, so
//! there is no separate setup step to forget.
//!
//!   RUNS         runs.<coworker>.<source>    jobs (work queue: deleted once handled)
//!   REPLIES      replies.<coworker>          answers for the connector to post (work queue)
//!   job-status   <job id>                    queued / running / done / failed / expired, failures
//!   post-tokens  <post>.<coworker>           "used" record of the run token service (24 h)
//!   connector    cursor.<channel id>         catch-up cursor per channel
//!   connector-lease  active                  which connector instance is active (15 s)
//!   auditor-lease    active                  which auditor instance is active (15 s)
//!   AUDIT        audit.<service>.<event>     audit events, kept 7 days in front of Postgres (ADR 0013)

pub use async_nats;
use async_nats::jetstream::{self, consumer, kv, stream};
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const RUNS: &str = "RUNS";
pub const REPLIES: &str = "REPLIES";
pub const WORKERS: &str = "workers";
pub const POSTER: &str = "connector";
pub const JOB_STATUS: &str = "job-status";
pub const POST_TOKENS: &str = "post-tokens";
pub const CONNECTOR: &str = "connector";
pub const CONNECTOR_LEASE: &str = "connector-lease";
pub const AUDITOR_LEASE: &str = "auditor-lease";
pub const PROPOSALS: &str = "proposals";
/// A proposed write can be approved for this long (ADR 0007: proposals expire).
pub const PROPOSAL_TTL_MS: i64 = 24 * 3600 * 1000;

/// Jobs older than this are expired with a "please ask again" reply (ADR 0009).
pub const MAX_JOB_AGE_MS: i64 = 24 * 3600 * 1000;
/// A job still queued after this gets one "I'm delayed" note in its thread.
pub const DELAYED_NOTE_AFTER_MS: i64 = 3 * 60 * 1000;
/// Real failures (not outages) before the fallback reply.
pub const MAX_FAILURES: u32 = 3;

/// One question to answer. The question text and who asked are *not* in the job: the run token
/// service reads them from Mattermost (ADR 0001), so a job can't claim to be from someone else.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    /// `<post>:<coworker>`; also the NATS message id, so a repeat publish is dropped.
    pub job_id: String,
    pub post_id: String,
    pub coworker: String,
    /// mention | dm | thread | schedule
    pub source: String,
    pub channel_id: String,
    /// The thread to answer in: the post's root, or the post itself.
    pub root_id: String,
    /// When the post was written (Mattermost `create_at`, ms).
    pub created_at_ms: i64,
    /// W3C traceparent of the connector's intake span, so the worker's run joins its trace.
    #[serde(default)]
    pub traceparent: Option<String>,
}

impl Job {
    pub fn id(post_id: &str, coworker: &str) -> String {
        format!("{post_id}:{coworker}")
    }
    pub fn subject(&self) -> String {
        format!("runs.{}.{}", self.coworker, self.source)
    }
}

/// An answer to post (the outbox, ADR 0009).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Reply {
    pub job_id: String,
    pub coworker: String,
    pub post_id: String,
    pub channel_id: String,
    pub root_id: String,
    pub message: String,
    /// answer | refusal | expired | fallback
    pub kind: String,
    /// W3C traceparent of the worker's job span, so posting the reply joins the same trace.
    #[serde(default)]
    pub traceparent: Option<String>,
    /// Proposed writes from this run (ids in `proposals`): the connector posts an approval card
    /// for each, in the same thread (phase 5).
    #[serde(default)]
    pub proposals: Vec<String>,
}

/// A write the model proposed and only the person who asked can approve (ADR 0001, phase 5).
/// Kept in the `proposals` bucket; its status only moves forward, by compare-and-set.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Proposal {
    pub id: String,
    /// create_ticket
    pub action: String,
    pub coworker: String,
    pub coworker_name: String,
    /// The coworker's bot, which is also its user in the target system.
    pub bot: String,
    pub requester: String,
    pub project: String,
    pub project_name: String,
    pub subject: String,
    pub description: String,
    pub run_id: String,
    #[serde(default)]
    pub trace_id: Option<String>,
    pub created_ms: i64,
    pub expires_ms: i64,
    /// pending, executing, approved, rejected, expired, failed
    pub status: String,
    #[serde(default)]
    pub decided_by: Option<String>,
    #[serde(default)]
    pub issue_id: Option<u64>,
    #[serde(default)]
    pub issue_url: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

impl Proposal {
    /// The card text for a proposal in its current state.
        pub fn card_text(&self) -> String {
            let p = self;
        let head = match p.status.as_str() {
            "pending" => format!("**Draft ticket** for {} · only @{} can approve it (expires in 24 hours)", p.project_name, p.requester),
            "approved" => format!(
                ":white_check_mark: **Filed** [#{} {}]({}) in {} · approved by @{}",
                p.issue_id.unwrap_or_default(),
                p.subject,
                p.issue_url.clone().unwrap_or_default(),
                p.project_name,
                p.decided_by.clone().unwrap_or_default()
            ),
            "rejected" => format!(":no_entry_sign: **Not filed** · rejected by @{}", p.decided_by.clone().unwrap_or_default()),
            "expired" => "**Not filed** · the draft expired before anyone approved it".to_string(),
            "failed" => format!(":warning: **Not filed** · Redmine refused it: {}", p.error.clone().unwrap_or_default()),
            other => format!("**Draft ticket** ({other})"),
        };
        let desc: String = p.description.chars().take(600).collect();
        let quoted = if desc.is_empty() { String::new() } else { format!("\n> {}", desc.replace('\n', "\n> ")) };
        format!("{head}\n**{}**{quoted}", p.subject)
    }
}

impl Reply {
    pub fn subject(&self) -> String {
        format!("replies.{}", self.coworker)
    }
}

/// A job's state in `job-status`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct JobStatus {
    /// queued | running | done | failed | expired
    pub state: String,
    pub failures: u32,
    pub coworker: String,
    pub channel_id: String,
    pub root_id: String,
    pub post_id: String,
    pub queued_ms: i64,
    pub updated_ms: i64,
    /// The "I'm delayed" note was posted.
    #[serde(default)]
    pub delayed_noted: bool,
    /// The connector posted the reply (so a redelivered reply isn't posted twice).
    #[serde(default)]
    pub replied: bool,
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Connects to NATS (NATS_URL), retrying while it starts up.
pub async fn connect() -> anyhow::Result<jetstream::Context> {
    Ok(jetstream::new(connect_client().await?))
}

/// The plain NATS connection, for core NATS subjects such as progress steps (ADR 0016).
pub async fn connect_client() -> anyhow::Result<async_nats::Client> {
    let url = std::env::var("NATS_URL").unwrap_or_else(|_| "nats://nats:4222".into());
    let mut wait = Duration::from_millis(500);
    loop {
        match async_nats::connect(&url).await {
            Ok(client) => return Ok(client),
            Err(e) if wait < Duration::from_secs(20) => {
                tracing::warn!(url, error = %e, "NATS not reachable yet; retrying");
                tokio::time::sleep(wait).await;
                wait *= 2;
            }
            Err(e) => return Err(anyhow::anyhow!("connecting to NATS at {url}: {e}")),
        }
    }
}

/// Creates (or updates) the streams, the workers' consumer and the buckets. Idempotent.
pub async fn setup(js: &jetstream::Context) -> anyhow::Result<()> {
    let work_queue = |name: &str, subjects: &str| stream::Config {
        name: name.into(),
        subjects: vec![subjects.into()],
        retention: stream::RetentionPolicy::WorkQueue,
        storage: stream::StorageType::File,
        duplicate_window: Duration::from_secs(2 * 3600),
        max_age: Duration::from_secs(48 * 3600),
        ..Default::default()
    };
    let runs = js.get_or_create_stream(work_queue(RUNS, "runs.>")).await.map_err(|e| anyhow::anyhow!("stream {RUNS}: {e}"))?;
    js.get_or_create_stream(work_queue(REPLIES, "replies.>")).await.map_err(|e| anyhow::anyhow!("stream {REPLIES}: {e}"))?;
    runs.get_or_create_consumer(
        WORKERS,
        consumer::pull::Config {
            durable_name: Some(WORKERS.into()),
            ack_wait: Duration::from_secs(60),
            max_ack_pending: std::env::var("MAX_RUNS_IN_FLIGHT").ok().and_then(|v| v.parse().ok()).unwrap_or(8),
            max_deliver: -1,
            ..Default::default()
        },
    )
    .await
    .map_err(|e| anyhow::anyhow!("consumer {WORKERS}: {e}"))?;
    crate::audit::setup(js).await?;
    for (bucket, max_age) in [
        (JOB_STATUS, Duration::from_secs(48 * 3600)),
        (POST_TOKENS, Duration::from_secs(24 * 3600)),
        (CONNECTOR, Duration::ZERO),
        (CONNECTOR_LEASE, Duration::from_secs(15)),
        (AUDITOR_LEASE, Duration::from_secs(15)),
        (PROPOSALS, Duration::from_secs(7 * 24 * 3600)),
    ] {
        if js.get_key_value(bucket).await.is_err() {
            js.create_key_value(kv::Config { bucket: bucket.into(), max_age, history: 1, ..Default::default() })
                .await
                .map_err(|e| anyhow::anyhow!("bucket {bucket}: {e}"))?;
        }
    }
    Ok(())
}

/// Reads a job's status (default if none).
pub async fn get_status(store: &kv::Store, job_id: &str) -> JobStatus {
    match store.get(kv_key(job_id)).await {
        Ok(Some(b)) => serde_json::from_slice(&b).unwrap_or_default(),
        _ => JobStatus::default(),
    }
}

pub async fn put_status(store: &kv::Store, job_id: &str, status: &JobStatus) {
    if let Err(e) = store.put(kv_key(job_id), serde_json::to_vec(status).unwrap_or_default().into()).await {
        tracing::warn!(job_id, error = %e, "couldn't write job-status");
    }
}

/// KV keys allow `[-/_=.a-zA-Z0-9]`; job ids hold a `:`.
pub fn kv_key(id: &str) -> String {
    id.replace(':', ".")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_subjects_and_keys() {
        let j = Job { job_id: Job::id("p123", "eng-api-gateway"), post_id: "p123".into(), coworker: "eng-api-gateway".into(), source: "mention".into(), channel_id: "c".into(), root_id: "p123".into(), created_at_ms: 0, traceparent: None };
        assert_eq!(j.job_id, "p123:eng-api-gateway");
        assert_eq!(j.subject(), "runs.eng-api-gateway.mention");
        assert_eq!(kv_key(&j.job_id), "p123.eng-api-gateway");
    }
}
