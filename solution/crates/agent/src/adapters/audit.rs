//! Audit events from the agent (ADR 0013): guard verdicts and intake refusals. Each carries who
//! asked, which coworker, and the rule; never the flagged text.

use crate::domain::verdict::{Action, Verdict};
use coworker_core::audit::{self, AuditEvent};

/// Who and what a run was, for its audit events.
#[derive(Clone, Default)]
pub struct RunIds {
    pub run_id: Option<String>,
    pub trace_id: Option<String>,
    pub post_id: Option<String>,
    pub job_id: Option<String>,
    pub requester: Option<String>,
    pub coworker: Option<String>,
    pub config_version: Option<u32>,
    pub audience: Option<String>,
}

impl RunIds {
    fn event(&self, name: &str) -> AuditEvent {
        let mut ev = AuditEvent::new("agent", name);
        ev.run_id = self.run_id.clone();
        ev.trace_id = self.trace_id.clone().filter(|t| !t.is_empty());
        ev.post_id = self.post_id.clone();
        ev.job_id = self.job_id.clone();
        ev.requester = self.requester.clone();
        ev.coworker = self.coworker.clone();
        ev.config_version = self.config_version.and_then(|v| i32::try_from(v).ok());
        ev.audience = self.audience.clone();
        ev
    }
}

/// Records every verdict that isn't "allow": stage, rule, detector, action, score and the names
/// it found. Called for runs that answered and for runs that failed.
pub async fn verdicts(verdicts: &[Verdict], who: &RunIds) {
    for v in verdicts.iter().filter(|v| v.action != Action::Allow) {
        let mut ev = who.event("guard_verdict");
        let full = serde_json::to_value(v).unwrap_or_default();
        ev.tool_or_rule = Some(format!("{:?} {}", v.stage, v.rule.as_str()));
        ev.outcome = Some(v.action.as_str().to_string());
        ev.detail = audit::verdict_detail(&full);
        audit::publish_logged(ev).await;
    }
}

/// A request refused at intake (G1).
pub async fn intake_refused(verdict: &Verdict, who: &RunIds) {
    let mut ev = who.event("intake_refused");
    ev.tool_or_rule = Some(format!("G1 {}", verdict.rule.as_str()));
    ev.outcome = Some(Action::Block.as_str().to_string());
    audit::publish_logged(ev).await;
}
