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

mod job;
mod proposal;
mod status;

pub use job::{Job, Reply};
pub use proposal::{PENDING_DRAFT_HEADLINE, Proposal, ProposalStatus};
pub use status::{JobState, JobStatus, get_status, put_status, try_get_status};

use async_nats::jetstream::{self, consumer, kv, stream};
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

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Connects to NATS at `url`, retrying while it starts up.
pub async fn connect(url: &str) -> anyhow::Result<jetstream::Context> {
    Ok(jetstream::new(connect_client(url).await?))
}

/// The plain NATS connection, for core NATS subjects such as progress steps (ADR 0016).
pub async fn connect_client(url: &str) -> anyhow::Result<async_nats::Client> {
    let mut wait = Duration::from_millis(500);
    let shown = without_password(url);
    loop {
        match options(url)?.connect(url).await {
            Ok(client) => return Ok(client),
            Err(e) if wait < Duration::from_secs(20) => {
                tracing::warn!(url = %shown, error = %e, "NATS not reachable yet; retrying");
                tokio::time::sleep(wait).await;
                wait *= 2;
            }
            Err(e) => return Err(anyhow::anyhow!("connecting to NATS at {shown}: {e}")),
        }
    }
}

/// Sign-in from the URL's user and password (deploy/nats/nats.conf): async-nats parses them
/// from the URL but doesn't send them, so they are passed as options.
fn options(url: &str) -> anyhow::Result<async_nats::ConnectOptions> {
    let addr: async_nats::ServerAddr = url.parse().map_err(|e| anyhow::anyhow!("NATS URL {}: {e}", without_password(url)))?;
    Ok(match (addr.username(), addr.password()) {
        (Some(user), Some(pass)) => async_nats::ConnectOptions::with_user_and_password(user.into(), pass.into()),
        _ => async_nats::ConnectOptions::new(),
    })
}

/// The URL for logs: `nats://worker:***@nats:4222` (each service signs in with its own user).
fn without_password(url: &str) -> String {
    match (url.find("://"), url.rfind('@')) {
        (Some(s), Some(at)) if at > s => {
            let user = url[s + 3..at].split(':').next().unwrap_or_default();
            format!("{}{user}:***{}", &url[..s + 3], &url[at..])
        }
        _ => url.to_string(),
    }
}

/// Creates (or updates) the streams, the workers' consumer and the buckets. Idempotent.
/// `max_runs_in_flight`: jobs the worker pool takes at once (the workers' consumer).
pub async fn setup(js: &jetstream::Context, max_runs_in_flight: i64) -> anyhow::Result<()> {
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
            max_ack_pending: max_runs_in_flight,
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

/// Opens one of the platform's key-value buckets (created by [`setup`]).
pub async fn bucket(js: &jetstream::Context, name: &str) -> anyhow::Result<kv::Store> {
    use anyhow::Context;
    js.get_key_value(name).await.with_context(|| format!("opening the {name} bucket"))
}

/// KV keys allow `[-/_=.a-zA-Z0-9]`; job ids hold a `:`.
pub fn kv_key(id: &str) -> String {
    id.replace(':', ".")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nats_passwords_stay_out_of_logs() {
        assert_eq!(without_password("nats://worker:s3cret@nats:4222"), "nats://worker:***@nats:4222");
        assert_eq!(without_password("nats://nats:4222"), "nats://nats:4222");
    }

    #[test]
    fn job_state_is_stored_as_its_name_and_unknown_names_read_as_none() {
        let st = JobStatus { state: Some(JobState::Running), ..Default::default() };
        let v = serde_json::to_value(&st).unwrap();
        assert_eq!(v["state"], "running");
        assert_eq!(serde_json::to_value(JobStatus::default()).unwrap()["state"], "");
        let old: JobStatus = serde_json::from_value(serde_json::json!({ "state": "parked", "failures": 1, "coworker": "", "channel_id": "", "root_id": "", "post_id": "", "queued_ms": 0, "updated_ms": 0 })).unwrap();
        assert!(old.is_new() && old.failures == 1 && !old.admitted);
    }

    #[test]
    fn ids_subjects_and_keys() {
        let j = Job { job_id: Job::id("p123", "eng-api-gateway"), post_id: "p123".into(), coworker: "eng-api-gateway".into(), source: "mention".into(), channel_id: "c".into(), root_id: "p123".into(), created_at_ms: 0, traceparent: None };
        assert_eq!(j.job_id, "p123:eng-api-gateway");
        assert_eq!(j.subject(), "runs.eng-api-gateway.mention");
        assert_eq!(kv_key(&j.job_id), "p123.eng-api-gateway");
    }
}
