//! Proposed writes and their approval (ADR 0001, 0008 G6; docs/tickets/P5-01).
//!
//! 1. **Propose.** The model calls `propose_ticket`. The Redmine server checks the draft as the
//!    requester and writes nothing. Here, G6: no secrets or personal data in the draft, at most
//!    3 proposals per run, the coworker still active. The proposal is recorded in the audit log,
//!    then stored in the `proposals` bucket, and the model is told it waits for approval.
//! 2. **Card.** The connector posts the draft in the thread with Approve and Reject.
//! 3. **Decide** (`POST /approvals`, Mattermost's button callback). Only the person who asked
//!    may decide, checked against Mattermost (the clicker's user id must be the requester's).
//!    The status moves by compare-and-set, so a double click files one ticket. Approve: the
//!    Redmine server files it as the coworker's own Redmine user, with who asked in the ticket.

use crate::AppState;
use crate::gateway::call_server;
use crate::tokens::gateway_claims;
use axum::{Json, extract::State};
use coworker_core::audit::{self, AuditEvent};
use coworker_core::config::Status;
use coworker_core::detect;
use coworker_core::mcp::{Outcome, ToolResult};
use coworker_core::queue::{self, Proposal};
use coworker_core::token::RunClaims;
use serde_json::{Value, json};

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
    ev.outcome = Some(p.status.clone());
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

/// Turns a checked draft from the Redmine server into a stored proposal (step 1).
pub async fn propose(state: &AppState, claims: &RunClaims, trace_id: Option<String>, draft: &Value) -> ToolResult {
    let Some(queue) = state.queue.as_ref() else { return ToolResult::rejected("proposals need the job queue (NATS), which isn't connected") };
    let Some(requester) = claims.sub.clone() else { return ToolResult::rejected("a ticket needs a person to approve it, and this run has none") };
    let s = |k: &str| draft[k].as_str().unwrap_or_default().to_string();
    let (project, subject, description) = (s("project"), s("subject"), s("description"));
    if let Some(why) = g6(&subject, &description) {
        return ToolResult::rejected(why);
    }
    {
        let mut per_run = state.proposals_per_run.lock().await;
        if per_run.len() > 10_000 {
            per_run.clear();
        }
        let n = per_run.entry(claims.run_id.clone()).or_insert(0);
        if *n >= MAX_PER_RUN {
            return ToolResult::rejected(format!("at most {MAX_PER_RUN} tickets per request; bulk changes aren't possible, each ticket needs its own approval"));
        }
        *n += 1;
    }
    let cfg = match state.configs.current(&claims.act).await {
        Ok(Some(c)) if c.status == Status::Active => c,
        Ok(Some(_)) => return ToolResult::rejected("this coworker is paused or deleted"),
        _ => return ToolResult::rejected("this coworker's config can't be read"),
    };
    let Some(bot) = cfg.bot.clone() else { return ToolResult::rejected("this coworker has no bot user, so it can't file tickets") };
    let now = queue::now_ms();
    let p = Proposal {
        id: uuid::Uuid::new_v4().simple().to_string(),
        action: "create_ticket".into(),
        coworker: cfg.id.clone(),
        coworker_name: cfg.display_name.clone(),
        bot,
        requester: requester.clone(),
        project_name: draft["project_name"].as_str().unwrap_or(&project).to_string(),
        project,
        subject,
        description,
        run_id: claims.run_id.clone(),
        trace_id,
        created_ms: now,
        expires_ms: now + queue::PROPOSAL_TTL_MS,
        status: "pending".into(),
        ..Default::default()
    };
    // On the record before it exists (ADR 0013).
    if let Err(e) = audit::publish(event("proposal_created", &p)).await {
        return ToolResult::rejected(format!("not drafted: {e}"));
    }
    if let Err(e) = queue.proposals.create(&p.id, serde_json::to_vec(&p).unwrap_or_default().into()).await {
        return ToolResult::rejected(format!("the draft couldn't be stored: {e}"));
    }
    tracing::info!(event = "proposal_created", proposal = %p.id, coworker = %p.coworker, requester = %p.requester, project = %p.project);
    ToolResult::ok(
        json!({
            "proposal_id": p.id,
            "status": "waiting for approval",
            "approver": format!("@{requester}"),
            "project": p.project,
            "project_name": p.project_name,
            "subject": p.subject,
            "note": "Nothing is filed yet. Tell the person their draft is shown below your answer and is filed only when they click Approve."
        }),
        vec![],
    )
}

/// The card text for a proposal in its current state.
pub fn card_text(p: &Proposal) -> String {
    p.card_text()
}

/// `POST /approvals`: a click on Approve or Reject (step 3).
pub async fn decide(State(state): State<AppState>, Json(body): Json<Value>) -> Json<Value> {
    let say = |t: String| Json(json!({ "ephemeral_text": t }));
    let Some(queue) = state.queue.as_ref() else { return say("Approvals are unavailable right now.".into()) };
    let id = body["context"]["proposal"].as_str().unwrap_or_default().to_string();
    let decision = body["context"]["decision"].as_str().unwrap_or_default().to_string();
    let user_id = body["user_id"].as_str().unwrap_or_default().to_string();
    let Ok(Some(entry)) = queue.proposals.entry(&id).await else { return say("This draft no longer exists.".into()) };
    let Ok(mut p) = serde_json::from_slice::<Proposal>(&entry.value) else { return say("This draft can't be read.".into()) };
    if p.status != "pending" {
        return say(format!("This draft was already {}.", p.status));
    }
    // Only the person who asked (ADR 0001), checked against Mattermost, not the button's payload.
    let internal = state.key.sign(&gateway_claims());
    let requester_id = match call_server(&state, "mattermost", &internal, "whois", json!({ "username": p.requester }), None).await.outcome {
        Outcome::Ok(v) => v["id"].as_str().unwrap_or_default().to_string(),
        _ => String::new(),
    };
    if requester_id.is_empty() || requester_id != user_id {
        let mut refused = event("proposal_decision_refused", &p);
        refused.outcome = Some("refused".into());
        refused.reason = Some("clicked by someone other than the requester".into());
        refused.detail["clicker_user_id"] = json!(user_id);
        audit::publish_logged(refused).await;
        return say(format!("Only @{} can approve or reject this draft.", p.requester));
    }
    if queue::now_ms() > p.expires_ms {
        p.status = "expired".into();
        let _ = queue.proposals.update(&id, serde_json::to_vec(&p).unwrap_or_default().into(), entry.revision).await;
        audit::publish_logged(event("proposal_expired", &p)).await;
        return Json(json!({ "update": { "message": card_text(&p), "props": { "attachments": [] } } }));
    }
    p.decided_by = Some(p.requester.clone());
    p.status = if decision == "approve" { "executing" } else { "rejected" }.into();
    // Compare-and-set: of two clicks, only one moves the draft on.
    let Ok(revision) = queue.proposals.update(&id, serde_json::to_vec(&p).unwrap_or_default().into(), entry.revision).await else {
        return say("Someone else decided this draft a moment ago.".into());
    };
    if p.status == "rejected" {
        audit::publish_logged(event("proposal_rejected", &p)).await;
        tracing::info!(event = "proposal_rejected", proposal = %p.id);
        return Json(json!({ "update": { "message": card_text(&p), "props": { "attachments": [] } } }));
    }
    // Approved: still allowed? The coworker may have been paused since it drafted this.
    let active = matches!(state.configs.current(&p.coworker).await, Ok(Some(c)) if c.status == Status::Active);
    if !active {
        p.status = "failed".into();
        p.error = Some("the coworker is paused or deleted".into());
    } else if let Err(e) = audit::publish(event("proposal_approved", &p)).await {
        // Fail closed (ADR 0013): no write without its record.
        p.status = "failed".into();
        p.error = Some(e.to_string());
    } else {
        let args = json!({
            "project": p.project, "subject": p.subject, "description": p.description,
            "as_user": p.bot, "requested_by": p.requester, "coworker_name": p.coworker_name, "proposal_id": p.id
        });
        match call_server(&state, "redmine", &internal, "create_ticket", args, None).await.outcome {
            Outcome::Ok(v) => {
                p.status = "approved".into();
                p.issue_id = v["id"].as_u64();
                p.issue_url = v["url"].as_str().map(str::to_string);
            }
            Outcome::Rejected(why) | Outcome::InvalidCall(why) => {
                p.status = "failed".into();
                p.error = Some(why);
            }
        }
    }
    let _ = queue.proposals.update(&id, serde_json::to_vec(&p).unwrap_or_default().into(), revision).await;
    audit::publish_logged(event(if p.status == "approved" { "write_executed" } else { "write_failed" }, &p)).await;
    tracing::info!(event = "proposal_decided", proposal = %p.id, status = %p.status, issue = ?p.issue_id);
    Json(json!({ "update": { "message": card_text(&p), "props": { "attachments": [] } } }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g6_blocks_secrets_and_personal_data_in_a_draft() {
        assert!(g6("Write the rotation runbook", "Steps for rotating the api-gateway credentials.").is_none());
        assert!(g6("Rotate", "The current password: Hunter2-Deploy-2026").unwrap().contains("secret"));
        assert!(g6("Call Lee", "His mobile is +44 7700 900 123").unwrap().contains("personal"));
    }

    #[test]
    fn the_card_says_who_may_approve_and_what_happened() {
        let mut p = Proposal { requester: "noa.tanaka".into(), project_name: "Engineering".into(), subject: "Rotation runbook".into(), status: "pending".into(), ..Default::default() };
        assert!(card_text(&p).contains("only @noa.tanaka can approve"));
        p.status = "approved".into();
        p.issue_id = Some(612);
        p.decided_by = Some("noa.tanaka".into());
        assert!(card_text(&p).contains("#612") && card_text(&p).contains("approved by @noa.tanaka"));
    }
}
