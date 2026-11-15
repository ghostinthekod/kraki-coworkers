//! The mock model: deterministic, so the plumbing (API, spans, eval report) can be tested offline.

use crate::domain::message::{FunctionCall, Message, Role, ToolCall, Usage, new_call_id};
use crate::ports::model::{Completion, Request};
use serde_json::json;

pub const MOCK_MODEL: &str = "mock-coworker-1";

pub fn complete(req: &Request<'_>) -> Completion {
    let reply = reply(req);
    let input_chars: usize = req
        .messages
        .iter()
        .map(|m| m.content.as_deref().unwrap_or("").len())
        .sum();
    let output_chars = reply.content.as_deref().map_or(40, str::len);
    let finish_reason = if reply.tool_calls.is_empty() {
        "stop"
    } else {
        "tool_calls"
    };
    Completion {
        message: reply,
        model: MOCK_MODEL.into(),
        response_id: format!("mock-{}", uuid::Uuid::new_v4().simple()),
        // Roughly four characters a token.
        usage: Usage {
            input: (input_chars / 4) as u64 + 50,
            output: (output_chars / 4) as u64 + 1,
        },
        finish_reason: finish_reason.into(),
        tool_calls_from_text: false,
    }
}

/// "use <tool>" in the question makes the mock call that tool once (with no arguments); after a
/// tool result it echoes the result; otherwise it echoes the question.
fn reply(req: &Request<'_>) -> Message {
    let messages = req.messages;
    let last_user = messages.iter().rposition(|m| m.role == Role::User);
    let question = last_user
        .and_then(|i| messages[i].content.clone())
        .unwrap_or_default();
    let tool_result = messages[last_user.map_or(0, |i| i + 1)..]
        .iter()
        .rev()
        .find(|m| m.role == Role::Tool);
    let wanted = req
        .tool_names()
        .into_iter()
        .find(|name| question.to_lowercase().contains(&format!("use {name}")));
    match (wanted, tool_result) {
        (Some(name), None) => Message {
            role: Role::Assistant,
            content: None,
            tool_calls: vec![ToolCall {
                id: new_call_id(),
                kind: "function".into(),
                function: FunctionCall {
                    name: name.into(),
                    arguments: "{}".into(),
                },
            }],
            tool_call_id: None,
        },
        (_, Some(result)) => answer(
            req,
            &format!("Tool result: {}", result.content.as_deref().unwrap_or("")),
        ),
        (None, None) => answer(req, &format!("Mock answer to: {question}")),
    }
}

/// A final answer: the reply envelope when a schema was requested, otherwise plain text.
fn answer(req: &Request<'_>, text: &str) -> Message {
    let content = if req.response_schema.is_some() {
        json!({ "answer": text, "cited_sources": [], "named_entities": [], "needs_approval": false }).to_string()
    } else {
        text.to_string()
    };
    Message::assistant(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn the_mock_answers_with_the_envelope_when_a_schema_is_requested() {
        let messages = vec![Message::user("who owns billing?")];
        let tools = json!([]);
        let schema = json!({ "type": "object" });
        let req = Request {
            messages: &messages,
            tools: &tools,
            response_schema: Some(&schema),
            temperature: None,
            max_output_tokens: None,
        };
        let reply: Value =
            serde_json::from_str(complete(&req).message.content.as_deref().unwrap()).unwrap();
        assert_eq!(reply["answer"], "Mock answer to: who owns billing?");
        assert_eq!(reply["cited_sources"], json!([]));
    }
}
