//! Step 1: a checked draft from the Redmine server becomes a stored proposal.

use super::{MAX_PER_RUN, event, g6};
use crate::state::{AppState, Queue};
use coworker_core::audit;
use coworker_core::config::{CoworkerConfig, Status};
use coworker_core::mcp::ToolResult;
use coworker_core::queue::{self, Proposal, ProposalStatus};
use coworker_core::token::RunClaims;
use serde_json::{Value, json};

/// The draft as a proposal waiting for the requester, or why there is none.
pub async fn propose(state: &AppState, claims: &RunClaims, trace_id: Option<String>, draft: &Value) -> ToolResult {
    try_propose(state, claims, trace_id, draft).await.unwrap_or_else(|refused| refused)
}

async fn try_propose(state: &AppState, claims: &RunClaims, trace_id: Option<String>, draft: &Value) -> Result<ToolResult, ToolResult> {
    let queue = state.queue.as_ref().ok_or_else(|| ToolResult::rejected("proposals need the job queue (NATS), which isn't connected"))?;
    let requester = claims.sub.clone().ok_or_else(|| ToolResult::rejected("a ticket needs a person to approve it, and this run has none"))?;
    let field = |k: &str| draft[k].as_str().unwrap_or_default().to_string();
    if let Some(why) = g6(&field("subject"), &field("description")) {
        return Err(ToolResult::rejected(why));
    }
    count_for_run(state, &claims.run_id).await?;
    let cfg = active_coworker(state, &claims.act).await?;
    let bot = cfg.bot.clone().ok_or_else(|| ToolResult::rejected("this coworker has no bot user, so it can't file tickets"))?;
    let p = new_proposal(&cfg, bot, requester, claims, trace_id, draft);
    store(queue, &p).await?;
    tracing::info!(event = "proposal_created", proposal = %p.id, coworker = %p.coworker, requester = %p.requester, project = %p.project);
    Ok(waiting_for_approval(&p))
}

/// At most [`MAX_PER_RUN`] proposals per run.
async fn count_for_run(state: &AppState, run_id: &str) -> Result<(), ToolResult> {
    let mut per_run = state.proposals_per_run.lock().await;
    if per_run.len() > 10_000 {
        per_run.clear();
    }
    let n = per_run.entry(run_id.to_string()).or_insert(0);
    if *n >= MAX_PER_RUN {
        return Err(ToolResult::rejected(format!("at most {MAX_PER_RUN} tickets per request; bulk changes aren't possible, each ticket needs its own approval")));
    }
    *n += 1;
    Ok(())
}

async fn active_coworker(state: &AppState, id: &str) -> Result<CoworkerConfig, ToolResult> {
    match state.configs.current(id).await {
        Ok(Some(c)) if c.status == Status::Active => Ok(c),
        Ok(Some(_)) => Err(ToolResult::rejected("this coworker is paused or deleted")),
        _ => Err(ToolResult::rejected("this coworker's config can't be read")),
    }
}

fn new_proposal(cfg: &CoworkerConfig, bot: String, requester: String, claims: &RunClaims, trace_id: Option<String>, draft: &Value) -> Proposal {
    let field = |k: &str| draft[k].as_str().unwrap_or_default().to_string();
    let now = queue::now_ms();
    Proposal {
        id: uuid::Uuid::new_v4().simple().to_string(),
        action: "create_ticket".into(),
        coworker: cfg.id.clone(),
        coworker_name: cfg.display_name.clone(),
        bot,
        requester,
        project_name: draft["project_name"].as_str().map(str::to_string).unwrap_or_else(|| field("project")),
        project: field("project"),
        subject: field("subject"),
        description: field("description"),
        run_id: claims.run_id.clone(),
        trace_id,
        created_ms: now,
        expires_ms: now + queue::PROPOSAL_TTL_MS,
        status: ProposalStatus::Pending,
        ..Default::default()
    }
}

/// On the record before it exists (ADR 0013), then in the bucket.
async fn store(queue: &Queue, p: &Proposal) -> Result<(), ToolResult> {
    audit::publish(event("proposal_created", p)).await.map_err(|e| ToolResult::rejected(format!("not drafted: {e}")))?;
    let bytes = serde_json::to_vec(p).map_err(|e| ToolResult::rejected(format!("the draft couldn't be stored: {e}")))?;
    queue.proposals.create(&p.id, bytes.into()).await.map_err(|e| ToolResult::rejected(format!("the draft couldn't be stored: {e}")))?;
    Ok(())
}

/// What the model is told: nothing is filed until the person approves.
fn waiting_for_approval(p: &Proposal) -> ToolResult {
    ToolResult::ok(
        json!({
            "proposal_id": p.id,
            "status": "waiting for approval",
            "approver": format!("@{}", p.requester),
            "project": p.project,
            "project_name": p.project_name,
            "subject": p.subject,
            "note": "Nothing is filed yet. Tell the person their draft is shown below your answer and is filed only when they click Approve."
        }),
        vec![],
    )
}
