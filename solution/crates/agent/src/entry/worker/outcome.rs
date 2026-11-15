//! What happens to a job after a try: pure decisions, so they can be tested without NATS.
//!
//!   answered     post the answer; the job is done
//!   refused      post the refusal (if any); drop the job
//!   unavailable  gateway, token service, Keycloak, audit log or model down (a model call that
//!                timed out, 429, 502, 503, 504): the job goes back (delayed) and this worker
//!                pauses fetching for a while; not counted as a failure of the job (ADR 0009)
//!   failed       anything else, a run over its time limit too (ADR 0018): count it; after 3,
//!                post the fallback reply and drop the job

use crate::adapters::token_service::Denied;
use crate::application::error::RunError;
pub use coworker_core::queue::JobState;

/// How one try of a job ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The answer, and the ids of proposed writes to show approval cards for.
    Answered {
        text: String,
        proposals: Vec<String>,
    },
    /// A refusal to post, or None (already answered, post gone): drop the job.
    Refused(Option<String>),
    Unavailable(String),
    Failed(String),
}

impl From<Denied> for Outcome {
    fn from(d: Denied) -> Self {
        match d {
            Denied::LoginRejected(why) | Denied::Unavailable(why) => Outcome::Unavailable(why),
            Denied::Refused(reply) => Outcome::Refused(reply),
            Denied::Failed(why) => Outcome::Failed(why),
        }
    }
}

impl From<&RunError> for Outcome {
    fn from(e: &RunError) -> Self {
        if e.is_outage() {
            Outcome::Unavailable(e.to_string())
        } else {
            Outcome::Failed(e.to_string())
        }
    }
}

/// What to do with the queue message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ack {
    /// Done: remove it from the queue.
    Done,
    /// Drop it for good (no retry).
    Term,
    /// Hand it back, to come again after the retry delay.
    Retry,
}

/// A reply to publish: its kind (`answer`, `refusal`, `fallback`, `expired`) and text.
#[derive(Debug, PartialEq, Eq)]
pub struct ReplyToPost {
    pub kind: &'static str,
    pub text: String,
    pub proposals: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Decision {
    pub reply: Option<ReplyToPost>,
    pub state: JobState,
    pub ack: Ack,
    /// Count this try as a failure of the job.
    pub count_failure: bool,
    /// Pause this worker's fetching for the retry delay (an outage).
    pub pause: bool,
}

pub const FALLBACK: &str = "Sorry, I couldn't put together an answer this time. Please try again later, or ask a colleague.";
pub const EXPIRED: &str = "Sorry, I couldn't get to this. Please ask again.";

/// What to do after a try, given how many failures the job had before it.
pub fn decide(outcome: Outcome, failures_before: u32, max_failures: u32) -> Decision {
    match outcome {
        Outcome::Answered { text, proposals } => Decision {
            reply: Some(ReplyToPost {
                kind: "answer",
                text,
                proposals,
            }),
            state: JobState::Done,
            ack: Ack::Done,
            count_failure: false,
            pause: false,
        },
        Outcome::Refused(text) => Decision {
            reply: text.map(|t| ReplyToPost {
                kind: "refusal",
                text: t,
                proposals: vec![],
            }),
            state: JobState::Done,
            ack: Ack::Term,
            count_failure: false,
            pause: false,
        },
        Outcome::Unavailable(_) => Decision {
            reply: None,
            state: JobState::Queued,
            ack: Ack::Retry,
            count_failure: false,
            pause: true,
        },
        Outcome::Failed(_) if failures_before + 1 >= max_failures => Decision {
            reply: Some(ReplyToPost {
                kind: "fallback",
                text: FALLBACK.into(),
                proposals: vec![],
            }),
            state: JobState::Failed,
            ack: Ack::Term,
            count_failure: true,
            pause: false,
        },
        Outcome::Failed(_) => Decision {
            reply: None,
            state: JobState::Queued,
            ack: Ack::Retry,
            count_failure: true,
            pause: false,
        },
    }
}

/// A job too old to answer (ADR 0009: 24 hours).
pub fn expired(created_at_ms: i64, now_ms: i64, max_age_ms: i64) -> bool {
    now_ms - created_at_ms > max_age_ms
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::error::RunErrorKind;
    use crate::ports::model::ModelError;

    #[test]
    fn an_answer_is_posted_and_the_job_done() {
        let d = decide(
            Outcome::Answered {
                text: "team-eng-billing".into(),
                proposals: vec!["p1".into()],
            },
            0,
            3,
        );
        assert_eq!(
            (d.state, d.ack, d.count_failure),
            (JobState::Done, Ack::Done, false)
        );
        assert_eq!(d.reply.unwrap().proposals, vec!["p1"]);
    }

    #[test]
    fn a_refusal_drops_the_job_with_or_without_a_reply() {
        let d = decide(
            Outcome::Refused(Some("I can't help with this one.".into())),
            0,
            3,
        );
        assert_eq!((d.reply.unwrap().kind, d.ack), ("refusal", Ack::Term));
        assert_eq!(decide(Outcome::Refused(None), 0, 3).reply, None);
    }

    #[test]
    fn an_outage_retries_without_counting_and_pauses_the_worker() {
        let d = decide(Outcome::Unavailable("model down".into()), 2, 3);
        assert_eq!(
            (d.state, d.ack, d.count_failure, d.pause),
            (JobState::Queued, Ack::Retry, false, true)
        );
        assert_eq!(d.reply, None, "an outage never gives up on the job");
    }

    #[test]
    fn failures_retry_until_the_third_then_post_the_fallback() {
        let d = decide(Outcome::Failed("bad".into()), 0, 3);
        assert_eq!((d.ack, d.count_failure, d.reply), (Ack::Retry, true, None));
        let d = decide(Outcome::Failed("bad".into()), 2, 3);
        assert_eq!((d.state, d.ack), (JobState::Failed, Ack::Term));
        assert_eq!(d.reply.unwrap().text, FALLBACK);
    }

    #[test]
    fn run_errors_become_outcomes_by_type_not_by_wording() {
        let err = |kind| RunError {
            kind,
            verdicts: vec![],
            trace_id: String::new(),
        };
        // An unreachable or overloaded model is an outage, whatever its message says; a run
        // over its time limit is a failure (it counts towards the fallback reply).
        assert!(matches!(
            Outcome::from(&err(RunErrorKind::TimedOut { secs: 240 })),
            Outcome::Failed(_)
        ));
        assert!(matches!(
            Outcome::from(&err(RunErrorKind::Model(ModelError::Status {
                code: 504,
                message: "gateway timeout".into()
            }))),
            Outcome::Unavailable(_)
        ));
        // A message that merely mentions "connect" or "503" no longer passes for an outage.
        assert!(matches!(
            Outcome::from(&err(RunErrorKind::Model(ModelError::BadResponse(
                "could not connect the 503 dots".into()
            )))),
            Outcome::Failed(_)
        ));
        assert!(matches!(
            Outcome::from(&err(RunErrorKind::Model(ModelError::Status {
                code: 500,
                message: String::new()
            }))),
            Outcome::Failed(_)
        ));
    }

    #[test]
    fn jobs_expire_after_the_maximum_age() {
        assert!(expired(0, 86_400_001, 86_400_000));
        assert!(!expired(0, 86_400_000, 86_400_000));
    }
}
