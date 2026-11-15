//! The eval path (ADR 0005): a signed eval context names the coworker, the requester and the
//! channel. Only where `EVAL_CONTEXT_KEY` is set.

use super::{Answer, Facts, claims_for, config_for, err, signed};
use crate::state::AppState;
use axum::http::{HeaderMap, StatusCode};
use coworker_core::config::Status;
use coworker_core::eval::{self, EvalError};
use serde_json::json;

pub(super) async fn from_eval_context(state: &AppState, headers: &HeaderMap, facts: &mut Facts) -> Result<Answer, Answer> {
    let header = |n: &str| headers.get(n).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    let ctx = eval::verify_context(state.eval_key.as_ref(), &header(eval::CONTEXT_HEADER), &header(eval::SIGNATURE_HEADER)).map_err(|e| match e {
        EvalError::Disabled => err(StatusCode::FORBIDDEN, "this gateway issues no tokens from eval contexts"),
        EvalError::BadSignature => err(StatusCode::FORBIDDEN, "eval context signature is invalid"),
        EvalError::BadContext(why) => err(StatusCode::BAD_REQUEST, &why),
    })?;
    facts.coworker = Some(ctx.coworker.clone());
    facts.requester = ctx.requester.clone();
    facts.audience = Some(ctx.channel.clone().unwrap_or_else(|| "dm".into()));
    // Evals may name a stored version (ADR 0007); otherwise the current one. Paused coworkers
    // still answer evals, so owners can test a change before resuming.
    let cfg = config_for(state, &ctx.coworker, ctx.config_version).await?;
    if cfg.status == Status::Deleted {
        return Err(err(StatusCode::FORBIDDEN, &format!("coworker `{}` is deleted", cfg.id)));
    }
    facts.config_version = Some(cfg.config_version);
    let channel = ctx.channel.clone().filter(|c| !c.is_empty() && c != "dm");
    let claims = claims_for(state, &cfg, ctx.requester.clone(), channel).await?;
    Ok(signed(state, &claims, json!({})))
}
