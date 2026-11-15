//! Chat messages in the OpenAI Chat Completions shape, which every model backend speaks.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Who wrote a message. Serialized as the OpenAI role names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    /// OpenAI's newer name for caller-supplied instructions; treated like `system`.
    Developer,
    User,
    Assistant,
    Tool,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::System => "system",
            Role::Developer => "developer",
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Tool => "tool",
        }
    }

    /// Instructions to the model. Callers may not send these: the platform layer always comes
    /// first (ADR 0007).
    pub fn is_instruction(self) -> bool {
        matches!(self, Role::System | Role::Developer)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl Message {
    pub fn text(role: Role, content: impl Into<String>) -> Self {
        Message {
            role,
            content: Some(content.into()),
            tool_calls: vec![],
            tool_call_id: None,
        }
    }
    pub fn system(content: impl Into<String>) -> Self {
        Self::text(Role::System, content)
    }
    pub fn user(content: impl Into<String>) -> Self {
        Self::text(Role::User, content)
    }
    pub fn assistant(content: impl Into<String>) -> Self {
        Self::text(Role::Assistant, content)
    }
    /// The result of one tool call, for the model.
    pub fn tool_result(call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Message {
            role: Role::Tool,
            content: Some(content.into()),
            tool_calls: vec![],
            tool_call_id: Some(call_id.into()),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolCall {
    /// Some OpenAI-compatible servers omit the id; one is generated so the tool message can refer to it.
    #[serde(default = "new_call_id")]
    pub id: String,
    #[serde(rename = "type", default = "function_type")]
    pub kind: String,
    pub function: FunctionCall,
}

fn function_type() -> String {
    "function".into()
}

/// A fresh tool-call id, for servers that leave it out.
pub fn new_call_id() -> String {
    format!("call_{}", &uuid::Uuid::new_v4().simple().to_string()[..12])
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FunctionCall {
    pub name: String,
    /// JSON-encoded arguments (OpenAI format). Some servers send an object instead; both are accepted.
    #[serde(deserialize_with = "arguments_as_json_string")]
    pub arguments: String,
}

fn arguments_as_json_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        Value::Null => "{}".into(),
        other => other.to_string(),
    })
}

/// Tokens a model call or a whole run used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
}

impl Usage {
    pub fn total(self) -> u64 {
        self.input + self.output
    }
}

impl std::ops::AddAssign for Usage {
    fn add_assign(&mut self, other: Usage) {
        self.input += other.input;
        self.output += other.output;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn roles_keep_their_openai_names_on_the_wire() {
        let m: Message =
            serde_json::from_value(json!({ "role": "developer", "content": "x" })).unwrap();
        assert!(m.role.is_instruction());
        assert_eq!(
            serde_json::to_value(Message::user("hi")).unwrap(),
            json!({ "role": "user", "content": "hi" })
        );
        assert!(
            serde_json::from_value::<Message>(json!({ "role": "wizard", "content": "x" })).is_err()
        );
    }

    #[test]
    fn usage_adds_up() {
        let mut u = Usage {
            input: 10,
            output: 2,
        };
        u += Usage {
            input: 5,
            output: 1,
        };
        assert_eq!((u.input, u.output, u.total()), (15, 3, 18));
    }
}
