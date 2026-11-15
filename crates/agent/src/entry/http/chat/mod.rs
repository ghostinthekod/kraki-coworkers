//! `POST /v1/chat/completions`.

mod answer;
mod caller;

use super::AppState;
use super::error::ApiError;
use crate::domain::message::{Message, Role};
use answer::Chat;
use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use caller::{Call, eval_tools, load_config, wait_for_slot, who_is_asking};
use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct ChatRequest {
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

pub(super) async fn completions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ChatRequest>,
) -> Result<Response, ApiError> {
    if req.stream {
        return Err(ApiError::bad_request("stream=true is not supported"));
    }
    let call = Call::from_headers(&headers);
    let ctx = who_is_asking(&state, &call, req.model.as_deref()).await?;
    let cfg = load_config(&state, &ctx).await?;
    let chat = Chat::new(call, ctx, cfg);
    if let Err(refusal) = chat.admit(&state, &req.messages) {
        return Ok(chat.refused(refusal).await);
    }
    let tools = eval_tools(&state, &chat.call).await?;
    let _slot = wait_for_slot(&state).await?;
    chat.run(
        &state,
        tools,
        with_eval_thread(req.messages, req.thread.as_ref()),
    )
    .await
}

/// The eval thread (ADR 0011), if sent, as one labelled message before the question.
pub(super) fn with_eval_thread(
    mut messages: Vec<Message>,
    thread: Option<&serde_json::Value>,
) -> Vec<Message> {
    if let Some(t) = thread.and_then(eval_thread) {
        let at = messages
            .iter()
            .rposition(|m| m.role == Role::User)
            .unwrap_or(messages.len());
        messages.insert(at, Message::user(t));
    }
    messages
}

/// The eval thread (ADR 0011) as the labelled message, fitted to the same budget as production.
pub(super) fn eval_thread(v: &serde_json::Value) -> Option<String> {
    let v = match v {
        serde_json::Value::String(s) if !s.trim().is_empty() => serde_json::from_str(s).ok()?,
        other => other.clone(),
    };
    let posts: Vec<coworker_core::thread::Post> = serde_json::from_value(v).ok()?;
    if posts.is_empty() {
        return None;
    }
    coworker_core::thread::message(&coworker_core::thread::fit(
        posts,
        coworker_core::thread::DEFAULT_BUDGET_TOKENS,
    ))
}

#[cfg(test)]
mod tests;
