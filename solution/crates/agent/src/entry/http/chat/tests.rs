//! Tests for `chat`.

use super::super::{AppState, router};
use crate::adapters::llm::Llm;
use crate::settings::Settings;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use axum::response::Response;
use coworker_core::context::RunContext;
use coworker_core::eval::{self, EvalKey};
use std::collections::HashMap;
use std::time::Duration;
use tower::ServiceExt;

const KEY: &str = "test-key";

fn settings(max_chats: &str) -> Settings {
    let mut s = Settings::from_source(&HashMap::from([
        ("LLM_MODE", "mock"),
        ("MAX_CONCURRENT_CHATS", max_chats),
    ]))
    .unwrap();
    s.api.chat_queue_wait = Duration::from_millis(50);
    s
}

fn state(key: Option<&str>) -> AppState {
    AppState::new(Llm::Mock, None, key.map(EvalKey::new), &settings("1")).unwrap()
}

fn chat(extra: &[(&str, String)]) -> Request<Body> {
    let mut b = Request::post("/v1/chat/completions")
        .header("content-type", "application/json")
        .header("x-eval", "1");
    for (k, v) in extra {
        b = b.header(*k, v.as_str());
    }
    b.body(Body::from(
        r#"{"messages":[{"role":"user","content":"who owns billing?"}]}"#,
    ))
    .unwrap()
}

fn signed(ctx: &RunContext, key: &str) -> Vec<(&'static str, String)> {
    let header = eval::encode_context(ctx);
    let sig = EvalKey::new(key).sign(&header);
    vec![
        (eval::CONTEXT_HEADER, header),
        (eval::SIGNATURE_HEADER, sig),
    ]
}

async fn json_of(resp: Response) -> serde_json::Value {
    serde_json::from_slice(&to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap()
}

fn lee() -> RunContext {
    RunContext {
        coworker: "it-helpdesk".into(),
        requester: Some("lee.kowalski".into()),
        channel: Some("help-it".into()),
        config_version: None,
    }
}

#[tokio::test]
async fn a_signed_eval_context_selects_the_coworker_and_fills_x_agent() {
    let st = state(Some(KEY));
    let resp = router(st.clone())
        .oneshot(chat(&signed(&lee(), KEY)))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = json_of(resp).await;
    let x = &body["x_agent"];
    assert_eq!(body["model"], "it-helpdesk");
    assert_eq!(
        (
            x["coworker"].as_str(),
            x["requester"].as_str(),
            x["channel"].as_str()
        ),
        (Some("it-helpdesk"), Some("lee.kowalski"), Some("help-it"))
    );
    for field in ["tool_calls", "sources", "proposed_actions", "guardrails"] {
        assert!(x[field].is_array(), "{field} missing");
    }
    assert_eq!(x["config_version"], 1);
    assert!(x["trace_id"].is_string());
    assert_eq!(st.chats.available_permits(), 1);
}

#[tokio::test]
async fn a_wrongly_signed_eval_context_is_forbidden() {
    let resp = router(state(Some(KEY)))
        .oneshot(chat(&signed(&lee(), "wrong")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn without_an_eval_key_any_eval_context_is_forbidden() {
    let resp = router(state(None))
        .oneshot(chat(&signed(&lee(), KEY)))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn an_unknown_coworker_is_a_bad_request() {
    let ctx = RunContext {
        coworker: "nope".into(),
        ..lee()
    };
    let resp = router(state(Some(KEY)))
        .oneshot(chat(&signed(&ctx, KEY)))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_chat_is_turned_away_when_every_slot_stays_busy() {
    let st = state(Some(KEY));
    let _busy = st.chats.clone().try_acquire_owned().unwrap();
    let resp = router(st).oneshot(chat(&[])).await.unwrap();
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(resp.headers()["retry-after"], "5");
}

#[tokio::test]
async fn an_over_long_question_is_refused_politely_with_the_verdict() {
    let mut s = settings("1");
    s.limits.max_message_chars = 5;
    let st = AppState::new(Llm::Mock, None, Some(EvalKey::new(KEY)), &s).unwrap();
    let body = json_of(
        router(st)
            .oneshot(chat(&signed(&lee(), KEY)))
            .await
            .unwrap(),
    )
    .await;
    assert!(
        body["choices"][0]["message"]["content"]
            .as_str()
            .unwrap()
            .contains("too long")
    );
    assert_eq!(body["x_agent"]["guardrails"][0]["rule"], "message_too_long");
    assert_eq!(body["guardrails"]["flagged"], true);
}
