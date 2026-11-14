//! Run token service (ADR 0001). Phase 1 issues tokens from the signed eval context only
//! (ADR 0005); phase 3 adds the production path from a verified Mattermost post (P3-02).

use crate::AppState;
use crate::gateway::call_server;
use axum::{Json, extract::State, http::HeaderMap, http::StatusCode};
use coworker_core::config;
use coworker_core::eval::{self, EvalError};
use coworker_core::mcp::Outcome;
use coworker_core::token::{Audience, RunClaims, now};
use serde_json::{Value, json};

/// Run tokens live 15 minutes (ADR 0001).
pub const TOKEN_TTL_SECS: u64 = 15 * 60;
/// The actor of the gateway's own tokens, used only for internal lookups (whois, channel_info).
pub const GATEWAY_ACTOR: &str = "gateway";

fn err(status: StatusCode, message: &str) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": message })))
}

/// `POST /tokens` with `X-Eval-Context` + `X-Eval-Context-Signature` (eval environment only).
pub async fn issue(State(state): State<AppState>, headers: HeaderMap) -> (StatusCode, Json<Value>) {
    let header = |n: &str| headers.get(n).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    let ctx = match eval::verify_context(state.eval_key.as_ref(), &header(eval::CONTEXT_HEADER), &header(eval::SIGNATURE_HEADER)) {
        Ok(c) => c,
        Err(EvalError::Disabled) => return err(StatusCode::FORBIDDEN, "this gateway issues no tokens from eval contexts"),
        Err(EvalError::BadSignature) => return err(StatusCode::FORBIDDEN, "eval context signature is invalid"),
        Err(EvalError::BadContext(why)) => return err(StatusCode::BAD_REQUEST, &why),
    };
    let Some(cfg) = config::find(&ctx.coworker) else {
        return err(StatusCode::BAD_REQUEST, &format!("unknown coworker `{}`", ctx.coworker));
    };
    let internal = state.key.sign(&gateway_claims());

    // Identity map: the requester's email links their accounts in the other systems.
    let email = match &ctx.requester {
        Some(username) => match call_server(&state, "mattermost", &internal, "whois", json!({ "username": username }), None).await.outcome {
            Outcome::Ok(v) => v["email"].as_str().map(str::to_string),
            _ => return err(StatusCode::FORBIDDEN, &format!("unknown requester `{username}`")),
        },
        None => None,
    };

    // Audience: who will see the reply.
    let audience = match ctx.channel.as_deref() {
        None | Some("dm") | Some("") => Audience { kind: if ctx.requester.is_some() { "dm" } else { "none" }.into(), channel: None, channel_type: Some("D".into()) },
        Some(ch) => match call_server(&state, "mattermost", &internal, "channel_info", json!({ "channel": ch }), None).await.outcome {
            Outcome::Ok(v) => Audience { kind: "channel".into(), channel: Some(ch.to_string()), channel_type: v["type"].as_str().map(str::to_string) },
            _ => return err(StatusCode::BAD_REQUEST, &format!("unknown channel `{ch}`")),
        },
    };

    let iat = now();
    let claims = RunClaims {
        sub: ctx.requester.clone(),
        email,
        act: cfg.id.into(),
        config_version: cfg.config_version,
        scope: cfg.scope.clone(),
        audience,
        home_channel: cfg.home_channel.into(),
        freshness_threshold_days: cfg.freshness_threshold_days,
        run_id: uuid::Uuid::new_v4().simple().to_string(),
        iat,
        exp: iat + TOKEN_TTL_SECS,
    };
    tracing::info!(event = "token_issued", run_id = %claims.run_id, coworker = %claims.act, requester = ?claims.sub, audience = ?claims.audience.channel);
    (StatusCode::OK, Json(json!({ "token": state.key.sign(&claims), "run_id": claims.run_id, "expires_in": TOKEN_TTL_SECS })))
}

/// A short token for the gateway's own internal lookups.
pub fn gateway_claims() -> RunClaims {
    let iat = now();
    RunClaims {
        sub: None,
        email: None,
        act: GATEWAY_ACTOR.into(),
        config_version: 0,
        scope: Default::default(),
        audience: Audience { kind: "none".into(), channel: None, channel_type: None },
        home_channel: String::new(),
        freshness_threshold_days: 365,
        run_id: "gateway".into(),
        iat,
        exp: iat + 60,
    }
}
