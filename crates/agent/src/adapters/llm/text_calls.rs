//! Tool calls a model wrote as text instead of using the tool-calling interface.

use crate::domain::message::{FunctionCall, Message, ToolCall, new_call_id};
use serde_json::Value;

/// Recovers `<tool_call>{"name": .., "arguments": {..}}</tool_call>` blocks (Qwen's native
/// format), or a reply that is nothing but such a JSON object (optionally in a ```json fence).
/// Only known tools (`known`) count, so ordinary replies that mention JSON are left alone.
pub fn tool_calls_from_text(content: &str, known: &[&str]) -> Vec<ToolCall> {
    let tagged: Vec<&str> = content
        .split("<tool_call>")
        .skip(1)
        .filter_map(|rest| rest.split("</tool_call>").next())
        .collect();
    let candidates = if tagged.is_empty() {
        vec![
            content
                .trim()
                .trim_start_matches("```json")
                .trim_start_matches("```")
                .trim_end_matches("```"),
        ]
    } else {
        tagged
    };
    // All or nothing: a half-recognised reply is treated as text.
    candidates
        .iter()
        .map(|c| parse_call(c, known))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

/// One `{"name": .., "arguments": {..}}` object naming a known tool, as a tool call.
fn parse_call(candidate: &str, known: &[&str]) -> Option<ToolCall> {
    let v: Value = serde_json::from_str(candidate.trim()).ok()?;
    let name = v.get("name")?.as_str()?;
    if !known.contains(&name) {
        return None;
    }
    let arguments = match v.get("arguments").or_else(|| v.get("parameters")) {
        Some(Value::String(s)) => s.clone(),
        Some(a @ Value::Object(_)) => a.to_string(),
        _ => "{}".into(),
    };
    let function = FunctionCall {
        name: name.into(),
        arguments,
    };
    Some(ToolCall {
        id: new_call_id(),
        kind: "function".into(),
        function,
    })
}

/// Makes a model message safe for the agent loop: fills missing tool-call ids and turns tool
/// calls written as text into real ones. Returns true when calls were recovered from text.
pub fn normalize(message: &mut Message, known: &[&str]) -> bool {
    for call in &mut message.tool_calls {
        if call.id.is_empty() {
            call.id = new_call_id();
        }
    }
    if !message.tool_calls.is_empty() {
        return false;
    }
    let recovered = message
        .content
        .as_deref()
        .map(|c| tool_calls_from_text(c, known))
        .unwrap_or_default();
    if recovered.is_empty() {
        return false;
    }
    message.tool_calls = recovered;
    message.content = None;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn assistant(v: Value) -> Message {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn arguments_sent_as_an_object_and_missing_ids_are_accepted() {
        let mut m = assistant(json!({
            "role": "assistant",
            "tool_calls": [{ "function": { "name": "who_owns", "arguments": { "service": "api-gateway" } } }]
        }));
        assert!(!normalize(&mut m, &["who_owns"]));
        assert_eq!(
            m.tool_calls[0].function.arguments,
            r#"{"service":"api-gateway"}"#
        );
        assert!(m.tool_calls[0].id.starts_with("call_"));
    }

    #[test]
    fn tool_calls_written_as_text_are_recovered_for_known_tools_only() {
        let tagged = r#"Let me check. <tool_call>{"name": "who_owns", "arguments": {"service": "billing"}}</tool_call>"#;
        let calls = tool_calls_from_text(tagged, &["who_owns"]);
        assert_eq!(calls[0].function.arguments, r#"{"service":"billing"}"#);
        assert!(tool_calls_from_text(tagged, &["search_docs"]).is_empty());

        let mut m = Message::assistant(tagged);
        assert!(normalize(&mut m, &["who_owns"]));
        assert_eq!((m.tool_calls.len(), m.content), (1, None));
    }

    #[test]
    fn ordinary_replies_stay_text() {
        assert!(tool_calls_from_text("The owner is team-eng-billing.", &["who_owns"]).is_empty());
        assert!(tool_calls_from_text(r#"{"answer": "x"}"#, &["who_owns"]).is_empty());
    }
}
