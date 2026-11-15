//! The messages on the streams: a job to run (`RUNS`) and an answer to post (`REPLIES`).

use serde::{Deserialize, Serialize};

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

impl Reply {
    pub fn subject(&self) -> String {
        format!("replies.{}", self.coworker)
    }
}
