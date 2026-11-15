//! Step 3: `POST /approvals`, a click on Approve or Reject.

use anyhow::Context;
use super::event;
use crate::servers;
use crate::state::{AppState, Queue};
use crate::tokens::gateway_claims;
use axum::{Json, extract::State};
use coworker_core::audit;
use coworker_core::config::Status;
use coworker_core::mcp::Outcome;
use coworker_core::queue::{self, Proposal, ProposalStatus};
use serde_json::{Value, json};

/// What Mattermost shows the clicker: a note only they see, or the updated card.
type Response = Json<Value>;

pub async fn decide(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    try_decide(&state, &body).await.unwrap_or_else(|r| r)
}

/// The click, from Mattermost's callback body.
struct Click {
    proposal: String,
    approve: bool,
    user_id: String,
}

impl Click {
    fn from_body(body: &Value) -> Self {
        let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
        Click { proposal: s(&body["context"]["proposal"]), approve: body["context"]["decision"] == "approve", user_id: s(&body["user_id"]) }
    }
}

async fn try_decide(state: &AppState, body: &Value) -> Result<Response, Response> {
    let queue = state.queue.as_ref().ok_or_else(|| say("Approvals are unavailable right now."))?;
    let click = Click::from_body(body);
    let (mut p, revision) = pending(queue, &click.proposal).await?;
    check_clicker(state, &p, &click.user_id).await?;
    if queue::now_ms() > p.expires_ms {
        p.status = ProposalStatus::Expired;
        let _ = save(queue, &p, revision).await;
        audit::publish_logged(event("proposal_expired", &p)).await;
        return Ok(updated_card(&p));
    }
    p.decided_by = Some(p.requester.clone());
    p.status = if click.approve { ProposalStatus::Executing } else { ProposalStatus::Rejected };
    // Compare-and-set: of two clicks, only one moves the draft on.
    let revision = save(queue, &p, revision).await.map_err(|_| say("Someone else decided this draft a moment ago."))?;
    if p.status == ProposalStatus::Rejected {
        audit::publish_logged(event("proposal_rejected", &p)).await;
        tracing::info!(event = "proposal_rejected", proposal = %p.id);
        return Ok(updated_card(&p));
    }
    execute(state, &mut p).await;
    let _ = save(queue, &p, revision).await;
    audit::publish_logged(event(if p.status == ProposalStatus::Approved { "write_executed" } else { "write_failed" }, &p)).await;
    tracing::info!(event = "proposal_decided", proposal = %p.id, status = %p.status, issue = ?p.issue_id);
    Ok(updated_card(&p))
}

/// The proposal and its revision, if it still waits for a decision.
async fn pending(queue: &Queue, id: &str) -> Result<(Proposal, u64), Response> {
    let Ok(Some(entry)) = queue.proposals.entry(id).await else { return Err(say("This draft no longer exists.")) };
    let p = serde_json::from_slice::<Proposal>(&entry.value).map_err(|_| say("This draft can't be read."))?;
    if p.status != ProposalStatus::Pending {
        return Err(say(&format!("This draft was already {}.", p.status)));
    }
    Ok((p, entry.revision))
}

/// Only the person who asked (ADR 0001), checked against Mattermost, not the button's payload.
async fn check_clicker(state: &AppState, p: &Proposal, user_id: &str) -> Result<(), Response> {
    let internal = state.key.sign(&gateway_claims());
    let requester_id = match servers::call(state, "mattermost", &internal, "whois", json!({ "username": p.requester }), None).await.outcome {
        Outcome::Ok(v) => v["id"].as_str().unwrap_or_default().to_string(),
        _ => String::new(),
    };
    if !requester_id.is_empty() && requester_id == user_id {
        return Ok(());
    }
    let mut refused = event("proposal_decision_refused", p);
    refused.outcome = Some("refused".into());
    refused.reason = Some("clicked by someone other than the requester".into());
    refused.detail["clicker_user_id"] = json!(user_id);
    audit::publish_logged(refused).await;
    Err(say(&format!("Only @{} can approve or reject this draft.", p.requester)))
}

/// Approved: files the ticket, if the coworker is still active (it may have been paused since it
/// drafted this) and the approval is on the record (fail closed, ADR 0013: no write without its
/// record).
async fn execute(state: &AppState, p: &mut Proposal) {
    let active = matches!(state.configs.current(&p.coworker).await, Ok(Some(c)) if c.status == Status::Active);
    if !active {
        return fail(p, "the coworker is paused or deleted".into());
    }
    if let Err(e) = audit::publish(event("proposal_approved", p)).await {
        return fail(p, e.to_string());
    }
    let args = json!({
        "project": p.project, "subject": p.subject, "description": p.description,
        "as_user": p.bot, "requested_by": p.requester, "coworker_name": p.coworker_name, "proposal_id": p.id
    });
    let internal = state.key.sign(&gateway_claims());
    match servers::call(state, "redmine", &internal, "create_ticket", args, None).await.outcome {
        Outcome::Ok(v) => {
            p.status = ProposalStatus::Approved;
            p.issue_id = v["id"].as_u64();
            p.issue_url = v["url"].as_str().map(str::to_string);
        }
        Outcome::Rejected(why) | Outcome::InvalidCall(why) => fail(p, why),
    }
}

fn fail(p: &mut Proposal, why: String) {
    p.status = ProposalStatus::Failed;
    p.error = Some(why);
}

/// Compare-and-set on the proposal; the new revision.
async fn save(queue: &Queue, p: &Proposal, revision: u64) -> anyhow::Result<u64> {
    queue.proposals.update(&p.id, serde_json::to_vec(p)?.into(), revision).await.context("saving the proposal")
}

fn say(text: &str) -> Response {
    Json(json!({ "ephemeral_text": text }))
}

fn updated_card(p: &Proposal) -> Response {
    Json(json!({ "update": { "message": p.card_text(), "props": { "attachments": [] } } }))
}
