//! Why a run failed. The error carries the verdicts recorded before the failure, so they reach
//! the audit log too (ADR 0013: every verdict that isn't "allow"), and tells an outage from a
//! broken job (ADR 0009).

use crate::domain::verdict::Verdict;
use crate::ports::model::ModelError;

#[derive(Debug)]
pub enum RunErrorKind {
    /// The model call failed.
    Model(ModelError),
    /// The run took longer than the coworker's `run_timeout_secs`.
    TimedOut { secs: u64 },
    /// Anything else (a bug).
    Internal(String),
}

#[derive(Debug)]
pub struct RunError {
    pub kind: RunErrorKind,
    /// Verdicts recorded before the run failed.
    pub verdicts: Vec<Verdict>,
    pub trace_id: String,
}

impl RunError {
    /// Something the run needs is down or overloaded: try the job again later, without counting
    /// a failure. ADR 0009 counts "model unreachable, timeout, 502/503" as unavailable: that is a
    /// model call that timed out. A whole run that outlives its time limit is counted as a
    /// failure instead: a question that always runs too long would otherwise come back until it
    /// expires, pausing the worker each time, and never get the fallback reply.
    pub fn is_outage(&self) -> bool {
        match &self.kind {
            RunErrorKind::Model(e) => e.is_outage(),
            RunErrorKind::TimedOut { .. } => false,
            RunErrorKind::Internal(_) => false,
        }
    }

    /// Short machine name, for `error.type` on spans.
    pub fn kind_name(&self) -> &'static str {
        match &self.kind {
            RunErrorKind::Model(e) => e.kind(),
            RunErrorKind::TimedOut { .. } => "run_timeout",
            RunErrorKind::Internal(_) => "agent_error",
        }
    }
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.kind {
            RunErrorKind::Model(e) => write!(f, "{e}"),
            RunErrorKind::TimedOut { secs } => write!(f, "run timed out after {secs} s"),
            RunErrorKind::Internal(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for RunError {}

impl From<ModelError> for RunErrorKind {
    fn from(e: ModelError) -> Self {
        RunErrorKind::Model(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(kind: RunErrorKind) -> RunError {
        RunError {
            kind,
            verdicts: vec![],
            trace_id: String::new(),
        }
    }

    #[test]
    fn model_outages_are_outages_other_failures_are_not() {
        assert!(
            !err(RunErrorKind::TimedOut { secs: 240 }).is_outage(),
            "a run over its time limit is a failure"
        );
        assert!(
            err(RunErrorKind::Model(ModelError::Unreachable(
                "refused".into()
            )))
            .is_outage()
        );
        assert!(
            err(RunErrorKind::Model(ModelError::Status {
                code: 503,
                message: String::new()
            }))
            .is_outage()
        );
        assert!(
            !err(RunErrorKind::Model(ModelError::Status {
                code: 400,
                message: String::new()
            }))
            .is_outage()
        );
        assert!(!err(RunErrorKind::Model(ModelError::BadResponse("x".into()))).is_outage());
        assert!(!err(RunErrorKind::Internal("bug".into())).is_outage());
        assert_eq!(
            err(RunErrorKind::TimedOut { secs: 240 }).to_string(),
            "run timed out after 240 s"
        );
    }
}
