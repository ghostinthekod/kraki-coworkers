//! A job's state in the `job-status` bucket, and reading and writing it.

use super::kv_key;
use async_nats::jetstream::kv;
use serde::{Deserialize, Serialize};

/// A job's state in `job-status`, stored as its lowercase name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobState {
    Queued,
    Running,
    Done,
    Failed,
    Expired,
}

impl JobState {
    pub fn as_str(self) -> &'static str {
        match self {
            JobState::Queued => "queued",
            JobState::Running => "running",
            JobState::Done => "done",
            JobState::Failed => "failed",
            JobState::Expired => "expired",
        }
    }
}

/// A job's state in `job-status`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct JobStatus {
    /// None before the job is queued (stored as "").
    #[serde(default, with = "state_or_empty")]
    pub state: Option<JobState>,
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
    /// G1 (ADR 0008) counted this job: later tries don't count it again.
    #[serde(default)]
    pub admitted: bool,
}

impl JobStatus {
    pub fn is(&self, state: JobState) -> bool {
        self.state == Some(state)
    }

    pub fn set(&mut self, state: JobState) {
        self.state = Some(state);
    }

    /// No status yet: the job was never queued.
    pub fn is_new(&self) -> bool {
        self.state.is_none()
    }

    /// Nothing more will happen to the job: answered, failed or expired.
    pub fn is_over(&self) -> bool {
        self.replied || self.is(JobState::Failed) || self.is(JobState::Expired)
    }
}

/// `JobStatus::state` on the wire: the state's name, or "" for none (as it always was).
mod state_or_empty {
    use super::JobState;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(state: &Option<JobState>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(state.map_or("", JobState::as_str))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<JobState>, D::Error> {
        let name = String::deserialize(d)?;
        // An empty or unknown state (another version's) reads as "none": the job starts over.
        Ok(JobState::deserialize(serde::de::value::StrDeserializer::<serde::de::value::Error>::new(&name)).ok())
    }
}

/// The job's status: Ok(None) when there is none yet, Err when the store couldn't be read (an
/// outage: try again later). A worker must not mistake an outage for "no status": that would reset
/// the job's failure count (docs/research/agent-code-review.md). A stored value that can't be
/// parsed is logged and read as "none": trying again wouldn't fix it.
pub async fn try_get_status(store: &kv::Store, job_id: &str) -> anyhow::Result<Option<JobStatus>> {
    let bytes = match store.get(kv_key(job_id)).await {
        Ok(Some(b)) => b,
        Ok(None) => return Ok(None),
        Err(e) => return Err(anyhow::anyhow!("reading job-status for {job_id}: {e}")),
    };
    match serde_json::from_slice(&bytes) {
        Ok(st) => Ok(Some(st)),
        Err(e) => {
            tracing::warn!(job_id, error = %e, "job-status is unreadable; treating it as none");
            Ok(None)
        }
    }
}

/// The job's status, or the default when there is none or it can't be read. Only for
/// best-effort uses (progress posts); decisions use [`try_get_status`].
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
