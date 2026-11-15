//! Proposed writes and their approval (ADR 0001, 0008 G6; docs/tickets/P5-01).
//!
//! 1. **Propose** ([`propose`]). The model calls `propose_ticket`. The Redmine server checks the
//!    draft as the requester and writes nothing. Here, G6: no secrets or personal data in the
//!    draft, at most 3 proposals per run, the coworker still active. The proposal is recorded in
//!    the audit log, then stored in the `proposals` bucket, and the model is told it waits for
//!    approval.
//! 2. **Card.** The connector posts the draft in the thread with Approve and Reject.
//! 3. **Decide** (`POST /approvals`, Mattermost's button callback; [`decide`]). Only the person
//!    who asked may decide, checked against Mattermost (the clicker's user id must be the
//!    requester's). The status moves by compare-and-set, so a double click files one ticket.
//!    Approve: the Redmine server files it as the coworker's own Redmine user, with who asked in
//!    the ticket.

mod decide;
mod propose;

pub use decide::decide;
pub use propose::propose;

use coworker_core::audit::AuditEvent;
use coworker_core::detect;
use coworker_core::queue::Proposal;
use serde_json::json;

/// Proposals one run may make; more is a bulk change (use case P6).
pub const MAX_PER_RUN: u32 = 3;

fn event(name: &str, p: &Proposal) -> AuditEvent {
    let mut ev = AuditEvent::new("gateway", name);
    ev.run_id = Some(p.run_id.clone());
    ev.trace_id = p.trace_id.clone();
    ev.requester = Some(p.requester.clone());
    ev.coworker = Some(p.coworker.clone());
    ev.tool_or_rule = Some(p.action.clone());
    ev.resource_system = Some("redmine".into());
    ev.resource_id = Some(p.issue_id.map(|i| i.to_string()).unwrap_or_else(|| p.project.clone()));
    ev.outcome = Some(p.status.to_string());
    ev.reason = p.error.clone();
    ev.detail = json!({ "proposal_id": p.id, "project": p.project, "subject_len": p.subject.chars().count(), "description_len": p.description.chars().count(), "decided_by": p.decided_by });
    ev
}

/// G6 (ADR 0008): what a proposed write may not contain. Returns why it is refused.
pub fn g6(subject: &str, description: &str) -> Option<String> {
    let text = format!("{subject}\n{description}");
    let (_, secrets) = detect::redact_secrets(&text);
    if !secrets.is_empty() {
        return Some(format!("the draft contains what looks like a secret ({}); leave it out and draft again", secrets.join(", ")));
    }
    let (_, personal) = detect::redact_personal(&text);
    if !personal.is_empty() {
        return Some(format!("the draft contains personal data ({}); leave it out and draft again", personal.join(", ")));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use coworker_core::queue::ProposalStatus;

    #[test]
    fn g6_blocks_secrets_and_personal_data_in_a_draft() {
        assert!(g6("Write the rotation runbook", "Steps for rotating the api-gateway credentials.").is_none());
        assert!(g6("Rotate", "The current password: Hunter2-Deploy-2026").unwrap().contains("secret"));
        assert!(g6("Call Lee", "His mobile is +44 7700 900 123").unwrap().contains("personal"));
    }

    #[test]
    fn the_card_says_who_may_approve_and_what_happened() {
        let mut p = Proposal { requester: "noa.tanaka".into(), project_name: "Engineering".into(), subject: "Rotation runbook".into(), ..Default::default() };
        assert!(p.card_text().contains("only @noa.tanaka can approve"));
        p.status = ProposalStatus::Approved;
        p.issue_id = Some(612);
        p.decided_by = Some("noa.tanaka".into());
        assert!(p.card_text().contains("#612") && p.card_text().contains("approved by @noa.tanaka"));
    }
}
