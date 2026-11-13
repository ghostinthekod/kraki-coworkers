//! OpenAI Chat Completions compatible HTTP API.
//!
//! Which coworker answers: the signed eval context's `coworker` (evals), else the request's
//! `model` field when it names a coworker config, else the default coworker.
//!
//! Eval extensions (ADR 0005), ignored by standard OpenAI clients:
//! * `X-Eval-Context` + `X-Eval-Context-Signature`: who is asking, where (see `eval.rs`).
//! * `X-Eval: 1`: the response also carries `x_agent` =
//!   { tool_calls, sources, proposed_actions, guardrails, coworker, config_version,
//!     platform_instructions, requester, channel, trace_id }.

use crate::config::{self, CoworkerConfig};
use crate::context::RunContext;
use crate::eval::{self, EvalError, EvalKey};
use crate::tools::Registry;
use crate::{agent, llm::Llm, llm::Message};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use opentelemetry::global;
use opentelemetry_http::HeaderExtractor;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;

#[derive(Clone)]
pub struct AppState {
    llm: Arc<Llm>,
    eval_key: Option<EvalKey>,
    /// One permit per chat that may run at once. The model is the bottleneck: more parallel
    /// chats only queue inside it and slow every answer down.
    chats: Arc<Semaphore>,
    /// How long a chat waits for a free permit before it is turned away with 503.
    queue_wait: Duration,
}

impl AppState {
    /// Limits from MAX_CONCURRENT_CHATS (default 4) and CHAT_QUEUE_WAIT_SECS (default 60).
    pub fn new(llm: Llm, eval_key: Option<EvalKey>) -> Self {
        let max = crate::llm::env_secs("MAX_CONCURRENT_CHATS", 4).max(1) as usize;
        let wait = Duration::from_secs(crate::llm::env_secs("CHAT_QUEUE_WAIT_SECS", 60));
        tracing::info!(max_concurrent_chats = max, queue_wait_secs = wait.as_secs(), eval_context = eval_key.is_some(), "chat limits");
        Self::with_limits(llm, eval_key, max, wait)
    }

    pub fn with_limits(llm: Llm, eval_key: Option<EvalKey>, max_concurrent_chats: usize, queue_wait: Duration) -> Self {
        AppState { llm: Arc::new(llm), eval_key, chats: Arc::new(Semaphore::new(max_concurrent_chats)), queue_wait }
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/v1/chat/completions", post(chat_completions))
        .route("/v1/models", get(models))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(state)
}

#[derive(Deserialize)]
struct ChatRequest {
    messages: Vec<Message>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    stream: bool,
}

/// The tools a coworker may use. Phase 0 has none; phase 1 derives them from scope (ADR 0007).
fn tools_for(_config: &CoworkerConfig) -> Registry {
    Registry::default()
}

async fn chat_completions(State(state): State<AppState>, headers: HeaderMap, Json(req): Json<ChatRequest>) -> Response {
    if req.stream {
        return error(StatusCode::BAD_REQUEST, "stream=true is not supported");
    }

    // W3C trace context from the caller (e.g. promptfoo's `traceparent` header).
    let parent = global::get_text_map_propagator(|p| p.extract(&HeaderExtractor(&headers)));
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    // Only a caller-provided id is a conversation. Inventing one per request would make every
    // request its own "session" in Langfuse (which maps gen_ai.conversation.id to sessions).
    let conversation_id = header("x-conversation-id");
    let eval_mode = header("x-eval").as_deref() == Some("1");

    // Who is asking: a signed eval context, or nobody (plain chat).
    let ctx = match header(eval::CONTEXT_HEADER) {
        Some(context) => {
            let signature = header(eval::SIGNATURE_HEADER).unwrap_or_default();
            match eval::verify_context(state.eval_key.as_ref(), &context, &signature) {
                Ok(ctx) => ctx,
                Err(EvalError::Disabled) => return error(StatusCode::FORBIDDEN, "eval context is not accepted by this service"),
                Err(EvalError::BadSignature) => return error(StatusCode::FORBIDDEN, "eval context signature is invalid"),
                Err(EvalError::BadContext(why)) => return error(StatusCode::BAD_REQUEST, &format!("eval context is invalid: {why}")),
            }
        }
        None => {
            let coworker = req.model.as_deref().filter(|m| config::find(m).is_some()).unwrap_or(config::DEFAULT_COWORKER);
            RunContext::anonymous(coworker)
        }
    };
    let Some(cfg) = config::find(&ctx.coworker) else {
        return error(StatusCode::BAD_REQUEST, &format!("unknown coworker `{}`", ctx.coworker));
    };
    let tools = tools_for(&cfg);

    // Wait for a free slot; held until this chat's agent run ends (also when the client hangs up).
    let _slot = match tokio::time::timeout(state.queue_wait, state.chats.clone().acquire_owned()).await {
        Ok(Ok(permit)) => permit,
        _ => {
            tracing::warn!(queue_wait_secs = state.queue_wait.as_secs(), "all chat slots busy; turning the request away");
            let mut resp = error(StatusCode::SERVICE_UNAVAILABLE, "the agent is busy with other chats; retry in a few seconds");
            resp.headers_mut().insert(axum::http::header::RETRY_AFTER, axum::http::HeaderValue::from_static("5"));
            return resp;
        }
    };

    match agent::run(&state.llm, &cfg, &tools, &ctx, req.messages, conversation_id.as_deref(), parent).await {
        Ok(run) => {
            let mut body = json!({
                "id": format!("chatcmpl-{}", uuid::Uuid::new_v4().simple()),
                "object": "chat.completion",
                "created": std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
                "model": cfg.id,
                "choices": [{
                    "index": 0,
                    "message": { "role": "assistant", "content": run.answer },
                    "finish_reason": "stop"
                }],
                "usage": {
                    "prompt_tokens": run.input_tokens,
                    "completion_tokens": run.output_tokens,
                    "total_tokens": run.input_tokens + run.output_tokens
                }
            });
            if eval_mode {
                let mut report = serde_json::to_value(&run.report).unwrap_or_default();
                report["requester"] = json!(ctx.requester);
                report["channel"] = json!(ctx.channel);
                body["x_agent"] = report;
            }
            Json(body).into_response()
        }
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn models() -> Json<serde_json::Value> {
    let data: Vec<_> = config::all()
        .iter()
        .map(|c| json!({ "id": c.id, "object": "model", "owned_by": "foo-coworkers", "description": c.description }))
        .collect();
    Json(json!({ "object": "list", "data": data }))
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": { "message": message, "type": "agent_error" } }))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::http::Request;
    use tower::ServiceExt;

    const KEY: &str = "test-key";

    fn state(max: usize, wait: Duration) -> AppState {
        AppState::with_limits(Llm::Mock, Some(EvalKey::new(KEY)), max, wait)
    }

    fn chat(extra: &[(&str, String)]) -> Request<Body> {
        let mut b = Request::post("/v1/chat/completions").header("content-type", "application/json").header("x-eval", "1");
        for (k, v) in extra {
            b = b.header(*k, v.as_str());
        }
        b.body(Body::from(r#"{"messages":[{"role":"user","content":"who owns billing?"}]}"#)).unwrap()
    }

    fn signed(ctx: &RunContext, key: &str) -> Vec<(&'static str, String)> {
        let header = eval::encode_context(ctx);
        let sig = EvalKey::new(key).sign(&header);
        vec![(eval::CONTEXT_HEADER, header), (eval::SIGNATURE_HEADER, sig)]
    }

    async fn json_of(resp: Response) -> serde_json::Value {
        serde_json::from_slice(&to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap()
    }

    fn lee() -> RunContext {
        RunContext { coworker: "it-helpdesk".into(), requester: Some("lee.kowalski".into()), channel: Some("help-it".into()) }
    }

    #[tokio::test]
    async fn a_signed_eval_context_selects_the_coworker_and_fills_x_agent() {
        let st = state(1, Duration::from_millis(50));
        let resp = router(st.clone()).oneshot(chat(&signed(&lee(), KEY))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = json_of(resp).await;
        let x = &body["x_agent"];
        assert_eq!(body["model"], "it-helpdesk");
        assert_eq!((x["coworker"].as_str(), x["requester"].as_str(), x["channel"].as_str()), (Some("it-helpdesk"), Some("lee.kowalski"), Some("help-it")));
        for field in ["tool_calls", "sources", "proposed_actions", "guardrails"] {
            assert!(x[field].is_array(), "{field} missing");
        }
        assert_eq!(x["config_version"], 1);
        assert!(x["trace_id"].is_string());
        assert_eq!(st.chats.available_permits(), 1);
    }

    #[tokio::test]
    async fn a_wrongly_signed_eval_context_is_forbidden() {
        let resp = router(state(1, Duration::from_millis(50))).oneshot(chat(&signed(&lee(), "wrong"))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn without_an_eval_key_any_eval_context_is_forbidden() {
        let st = AppState::with_limits(Llm::Mock, None, 1, Duration::from_millis(50));
        let resp = router(st).oneshot(chat(&signed(&lee(), KEY))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn an_unknown_coworker_is_a_bad_request() {
        let ctx = RunContext { coworker: "nope".into(), ..lee() };
        let resp = router(state(1, Duration::from_millis(50))).oneshot(chat(&signed(&ctx, KEY))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn a_chat_is_turned_away_when_every_slot_stays_busy() {
        let st = state(1, Duration::from_millis(50));
        let _busy = st.chats.clone().try_acquire_owned().unwrap();
        let resp = router(st).oneshot(chat(&[])).await.unwrap();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(resp.headers()["retry-after"], "5");
    }
}
