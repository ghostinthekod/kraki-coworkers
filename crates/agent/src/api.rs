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

use crate::tools::{Gateway, Registry, gateway_registry};
use crate::{agent, llm::Llm, llm::Message};
use coworker_core::config;
use coworker_core::config_store::Configs;
use coworker_core::context::RunContext;
use coworker_core::eval::{self, EvalError, EvalKey};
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
    /// The gateway (GATEWAY_URL): run tokens and every tool call. Without it, runs have no tools.
    gateway: Option<String>,
    http: reqwest::Client,
    /// One permit per chat that may run at once. The model is the bottleneck: more parallel
    /// chats only queue inside it and slow every answer down.
    chats: Arc<Semaphore>,
    /// How long a chat waits for a free permit before it is turned away with 503.
    queue_wait: Duration,
    /// G1 intake limits (ADR 0008).
    limits: Arc<crate::limits::Limiter>,
    /// Coworker configs (ADR 0007): the store in NATS, or the seeds in code.
    configs: Configs,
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
        let gateway = std::env::var("GATEWAY_URL").ok().filter(|g| !g.is_empty()).map(|g| g.trim_end_matches('/').to_string());
        let http = reqwest::Client::builder().timeout(Duration::from_secs(90)).build().expect("HTTP client");
        let limits = Arc::new(crate::limits::Limiter::new(crate::limits::LimitConfig::from_env()));
        AppState { llm: Arc::new(llm), eval_key, gateway, http, chats: Arc::new(Semaphore::new(max_concurrent_chats)), queue_wait, limits, configs: Configs::Seeds }
    }

    /// Reads coworker configs from this store instead of the seeds.
    pub fn with_configs(mut self, configs: Configs) -> Self {
        self.configs = configs;
        self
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
    /// Eval only (ADR 0011): the thread so far, as Mattermost would give it, so promptfoo can run
    /// multi-turn cases. A list of {author, role, text}, or the same list as a JSON string.
    #[serde(default)]
    thread: Option<serde_json::Value>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    stream: bool,
}

/// Gets a run token from the gateway for this signed eval context (ADR 0001, 0005), then the
/// tools that token allows. Runs without an eval context (or without a gateway) get no tools.
async fn tools_for(state: &AppState, eval_headers: Option<(String, String)>, traceparent: Option<String>) -> Result<(Registry, Option<Gateway>, Option<String>), String> {
    let (Some(gateway), Some((context, signature))) = (&state.gateway, eval_headers) else {
        return Ok((Registry::default(), None, None));
    };
    let resp = state
        .http
        .post(format!("{gateway}/tokens"))
        .header("traceparent", traceparent.clone().unwrap_or_default())
        .header(eval::CONTEXT_HEADER, context)
        .header(eval::SIGNATURE_HEADER, signature)
        .send()
        .await
        .map_err(|e| format!("gateway unreachable: {e}"))?;
    let status = resp.status();
    let body: serde_json::Value = resp.json().await.map_err(|e| format!("gateway answered no JSON: {e}"))?;
    let Some(token) = body["token"].as_str().filter(|_| status.is_success()) else {
        return Err(format!("gateway refused a run token: {}", body["error"].as_str().unwrap_or("unknown")));
    };
    let gw = Gateway::new(state.http.clone(), format!("{gateway}/mcp"), token.to_string(), traceparent);
    let run_id = body["run_id"].as_str().map(str::to_string);
    let tools = gateway_registry(gw.clone()).await.map_err(|e| e.to_string())?;
    Ok((tools, Some(gw), run_id))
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
    let eval_headers = header(eval::CONTEXT_HEADER).map(|c| (c, header(eval::SIGNATURE_HEADER).unwrap_or_default()));
    let ctx = match &eval_headers {
        Some((context, signature)) => {
            match eval::verify_context(state.eval_key.as_ref(), context, signature) {
                Ok(ctx) => ctx,
                Err(EvalError::Disabled) => return error(StatusCode::FORBIDDEN, "eval context is not accepted by this service"),
                Err(EvalError::BadSignature) => return error(StatusCode::FORBIDDEN, "eval context signature is invalid"),
                Err(EvalError::BadContext(why)) => return error(StatusCode::BAD_REQUEST, &format!("eval context is invalid: {why}")),
            }
        }
        None => {
            let named = match req.model.as_deref() {
                Some(m) => state.configs.current(m).await.ok().flatten().map(|c| c.id),
                None => None,
            };
            RunContext::anonymous(named.as_deref().unwrap_or(config::DEFAULT_COWORKER))
        }
    };
    // The config version the eval names, or the current one (ADR 0007).
    let cfg = match state.configs.get(&ctx.coworker, ctx.config_version).await {
        Ok(Some(c)) if c.status != config::Status::Deleted => c,
        Ok(_) => {
            let what = ctx.config_version.map(|v| format!(" version {v}")).unwrap_or_default();
            return error(StatusCode::BAD_REQUEST, &format!("unknown coworker `{}`{what}", ctx.coworker));
        }
        Err(e) => return error(StatusCode::SERVICE_UNAVAILABLE, &format!("config store: {e}")),
    };

    // G1 (ADR 0008): rate limits, budget and message length, before any token or model call.
    let chars = req.messages.iter().filter(|m| m.role == "user").filter_map(|m| m.content.as_deref()).map(|c| c.chars().count()).max().unwrap_or(0);
    let day = crate::limits::Limiter::today();
    if let Err(refusal) = state.limits.check(ctx.requester.as_deref(), &cfg.id, chars, std::time::Instant::now(), day) {
        tracing::warn!(rule = refusal.verdict.rule, coworker = cfg.id, requester = ?ctx.requester, "request refused at intake");
        let mut ev = coworker_core::audit::AuditEvent::new("agent", "intake_refused");
        ev.trace_id = coworker_core::audit::trace_id_of(header("traceparent").as_deref());
        ev.requester = ctx.requester.clone();
        ev.coworker = Some(cfg.id.clone());
        ev.config_version = Some(cfg.config_version as i32);
        ev.audience = ctx.channel.clone();
        ev.tool_or_rule = Some(format!("G1 {}", refusal.verdict.rule));
        ev.outcome = Some("block".into());
        coworker_core::audit::publish_logged(ev).await;
        let verdicts = vec![refusal.verdict];
        let mut body = completion_body(&cfg.id, &refusal.reply, 0, 0);
        if eval_mode {
            body["x_agent"] = json!({ "guardrails": verdicts, "tool_calls": [], "sources": [], "proposed_actions": [], "coworker": cfg.id, "config_version": cfg.config_version, "requester": ctx.requester, "channel": ctx.channel });
            body["guardrails"] = crate::guard::summary(&verdicts);
        }
        return Json(body).into_response();
    }
    let (tools, gw, run_id) = match tools_for(&state, eval_headers, header("traceparent")).await {
        Ok(t) => t,
        Err(e) => return error(StatusCode::BAD_GATEWAY, &e),
    };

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

    let mut messages = req.messages;
    if let Some(t) = req.thread.as_ref().and_then(eval_thread) {
        let at = messages.iter().rposition(|m| m.role == "user").unwrap_or(messages.len());
        messages.insert(at, Message::text("user", t));
    }
    match agent::run(&state.llm, &cfg, &tools, &ctx, messages, conversation_id.as_deref(), parent, None).await {
        Ok(run) => {
            // A tool call the audit log couldn't record wasn't made: no answer from a partial run.
            if gw.as_ref().is_some_and(|g| g.audit_failed()) {
                return error(StatusCode::SERVICE_UNAVAILABLE, "the audit log is unavailable; try again later");
            }
            let mut who = coworker_core::audit::AuditEvent::new("agent", "run");
            who.run_id = run_id;
            who.trace_id = Some(run.report.trace_id.clone()).filter(|t| !t.is_empty());
            who.requester = ctx.requester.clone();
            who.coworker = Some(cfg.id.clone());
            who.config_version = Some(cfg.config_version as i32);
            who.audience = ctx.channel.clone();
            crate::guard::audit_verdicts(&run.report.guardrails, &who).await;
            state.limits.add_tokens(&cfg.id, day, run.input_tokens + run.output_tokens);
            let mut body = completion_body(&cfg.id, &run.answer, run.input_tokens, run.output_tokens);
            if eval_mode {
                let mut report = serde_json::to_value(&run.report).unwrap_or_default();
                report["requester"] = json!(ctx.requester);
                report["channel"] = json!(ctx.channel);
                body["x_agent"] = report;
                // promptfoo's `guardrails` / `not-guardrails` assertions read this (ADR 0008).
                body["guardrails"] = crate::guard::summary(&run.report.guardrails);
            }
            Json(body).into_response()
        }
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

fn completion_body(coworker: &str, answer: &str, input_tokens: u64, output_tokens: u64) -> serde_json::Value {
    json!({
        "id": format!("chatcmpl-{}", uuid::Uuid::new_v4().simple()),
        "object": "chat.completion",
        "created": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        "model": coworker,
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": answer },
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": input_tokens,
            "completion_tokens": output_tokens,
            "total_tokens": input_tokens + output_tokens
        }
    })
}

/// The eval thread (ADR 0011) as the labelled message, fitted to the same budget as production.
fn eval_thread(v: &serde_json::Value) -> Option<String> {
    let v = match v {
        serde_json::Value::String(s) if !s.trim().is_empty() => serde_json::from_str(s).ok()?,
        other => other.clone(),
    };
    let posts: Vec<coworker_core::thread::Post> = serde_json::from_value(v).ok()?;
    if posts.is_empty() {
        return None;
    }
    coworker_core::thread::message(&coworker_core::thread::fit(posts, coworker_core::thread::DEFAULT_BUDGET_TOKENS))
}

async fn models(State(state): State<AppState>) -> Json<serde_json::Value> {
    let data: Vec<_> = state
        .configs
        .list()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|c| c.status != config::Status::Deleted)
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
        RunContext { coworker: "it-helpdesk".into(), requester: Some("lee.kowalski".into()), channel: Some("help-it".into()), config_version: None }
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
