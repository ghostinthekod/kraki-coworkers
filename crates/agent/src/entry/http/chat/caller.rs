//! What a chat needs before its run: who is asking, the coworker's config, the eval tools and a
//! free slot.

use crate::adapters::gateway::{self, EvalTools, GatewayError};
use crate::entry::http::AppState;
use crate::entry::http::error::ApiError;
use crate::observability::Parent;
use axum::http::HeaderMap;
use coworker_core::config::{self, CoworkerConfig};
use coworker_core::context::RunContext;
use coworker_core::eval::{self, EvalError};
use tokio::sync::OwnedSemaphorePermit;

/// What the request headers say about the call.
pub(super) struct Call {
    /// W3C trace context from the caller (promptfoo's `traceparent` header).
    pub(super) parent: Parent,
    pub(super) traceparent: Option<String>,
    /// Only a caller-provided id is a conversation. Inventing one per request would make every
    /// request its own "session" in Langfuse (which maps gen_ai.conversation.id to sessions).
    pub(super) conversation_id: Option<String>,
    /// `X-Eval: 1`: the response carries the `x_agent` report.
    pub(super) eval_mode: bool,
    /// The signed eval context and its signature, if sent.
    pub(super) eval_context: Option<(String, String)>,
}

impl Call {
    pub(super) fn from_headers(headers: &HeaderMap) -> Self {
        let header = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        Call {
            parent: Parent::from_headers(headers),
            traceparent: header("traceparent"),
            conversation_id: header("x-conversation-id"),
            eval_mode: header("x-eval").as_deref() == Some("1"),
            eval_context: header(eval::CONTEXT_HEADER)
                .map(|c| (c, header(eval::SIGNATURE_HEADER).unwrap_or_default())),
        }
    }
}

/// Who is asking: the signed eval context, or nobody (plain chat) with the coworker the request's
/// `model` names, else the default one.
pub(super) async fn who_is_asking(
    state: &AppState,
    call: &Call,
    model: Option<&str>,
) -> Result<RunContext, ApiError> {
    if let Some((context, signature)) = &call.eval_context {
        return eval::verify_context(state.eval_key.as_ref(), context, signature).map_err(
            |e| match e {
                EvalError::Disabled => {
                    ApiError::forbidden("eval context is not accepted by this service")
                }
                EvalError::BadSignature => ApiError::forbidden("eval context signature is invalid"),
                EvalError::BadContext(why) => {
                    ApiError::bad_request(format!("eval context is invalid: {why}"))
                }
            },
        );
    }
    let named = match model {
        // A store that can't be read is an outage, not "no such coworker".
        Some(m) => state
            .configs
            .current(m)
            .await
            .map_err(|e| config_store_down(&e))?
            .map(|c| c.id),
        None => None,
    };
    Ok(RunContext::anonymous(
        named.as_deref().unwrap_or(config::DEFAULT_COWORKER),
    ))
}

/// The config version the eval names, or the current one (ADR 0007).
pub(super) async fn load_config(
    state: &AppState,
    ctx: &RunContext,
) -> Result<CoworkerConfig, ApiError> {
    match state
        .configs
        .get(&ctx.coworker, ctx.config_version)
        .await
        .map_err(|e| config_store_down(&e))?
    {
        Some(c) if c.status != config::Status::Deleted => Ok(c),
        _ => {
            let what = ctx
                .config_version
                .map(|v| format!(" version {v}"))
                .unwrap_or_default();
            Err(ApiError::bad_request(format!(
                "unknown coworker `{}`{what}",
                ctx.coworker
            )))
        }
    }
}

pub(super) fn config_store_down(e: &dyn std::fmt::Display) -> ApiError {
    tracing::error!(error = %e, "config store unavailable");
    ApiError::unavailable(
        "the coworker configs can't be read right now; try again later",
        30,
    )
}

/// A run token and tools for the signed eval context. No signed context (or no gateway):
/// nobody to read as, so no tools.
pub(super) async fn eval_tools(
    state: &AppState,
    call: &Call,
) -> Result<Option<EvalTools>, ApiError> {
    let (Some(gw), Some((context, signature))) = (&state.gateway, &call.eval_context) else {
        return Ok(None);
    };
    gateway::eval_tools(
        &state.http,
        gw,
        context,
        signature,
        call.traceparent.clone(),
    )
    .await
    .map(Some)
    .map_err(gateway_error)
}

/// A gateway failure for the API caller: a refusal says why; anything else is logged and the
/// caller gets a short message without internal addresses.
pub(super) fn gateway_error(e: GatewayError) -> ApiError {
    match e {
        GatewayError::Refused(why) => ApiError::bad_gateway(why),
        GatewayError::AuditUnavailable(_) => {
            tracing::warn!(error = %e, "no run: the audit log is unavailable");
            ApiError::unavailable("the audit log is unavailable; retry shortly", 30)
        }
        GatewayError::Unreachable(_) => {
            tracing::error!(error = %e, "no run: the gateway can't be reached");
            ApiError::bad_gateway("the gateway can't be reached right now")
        }
    }
}

/// A free chat slot, held until this chat's run ends (also when the client hangs up).
pub(super) async fn wait_for_slot(state: &AppState) -> Result<OwnedSemaphorePermit, ApiError> {
    match tokio::time::timeout(state.queue_wait, state.chats.clone().acquire_owned()).await {
        Ok(Ok(slot)) => Ok(slot),
        _ => {
            tracing::warn!(
                queue_wait_secs = state.queue_wait.as_secs(),
                "all chat slots busy; turning the request away"
            );
            Err(ApiError::unavailable(
                "the agent is busy with other chats; retry in a few seconds",
                5,
            ))
        }
    }
}
