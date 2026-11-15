//! Model backends.
//!
//! * `mock`   (default): a deterministic stand-in for a chat model, so the API, spans and
//!   eval plumbing run with no model at all. It calls a tool when the question names one
//!   (`use <tool>`), otherwise it answers with a fixed text.
//! * `openai`: any OpenAI-compatible Chat Completions endpoint (Ollama, vLLM, LiteLLM...).
//!   LLM_BASE_URL, LLM_API_KEY, LLM_MODEL. Only openly licensed models (ADR 0008, docs/models.md).

use crate::genai;
use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tracing_opentelemetry::OpenTelemetrySpanExt;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Message {
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl Message {
    pub fn text(role: &str, content: impl Into<String>) -> Self {
        Message { role: role.into(), content: Some(content.into()), tool_calls: vec![], tool_call_id: None }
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

fn new_call_id() -> String {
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

/// Recovers tool calls a model wrote as text instead of using the tool-calling interface:
/// `<tool_call>{"name": .., "arguments": {..}}</tool_call>` blocks (Qwen's native format), or a
/// reply that is nothing but such a JSON object (optionally in a ```json fence). Only known tools
/// (`known`) count, so ordinary replies that mention JSON are left alone.
pub fn tool_calls_from_text(content: &str, known: &[&str]) -> Vec<ToolCall> {
    let tagged: Vec<&str> = content
        .split("<tool_call>")
        .skip(1)
        .filter_map(|rest| rest.split("</tool_call>").next())
        .collect();
    let candidates = if tagged.is_empty() {
        let bare = content.trim().trim_start_matches("```json").trim_start_matches("```").trim_end_matches("```");
        vec![bare]
    } else {
        tagged
    };
    let parsed: Vec<Option<ToolCall>> = candidates
        .iter()
        .map(|c| {
            let v: Value = serde_json::from_str(c.trim()).ok()?;
            let name = v.get("name")?.as_str()?;
            if !known.contains(&name) {
                return None;
            }
            let arguments = match v.get("arguments").or_else(|| v.get("parameters")) {
                Some(Value::String(s)) => s.clone(),
                Some(a @ Value::Object(_)) => a.to_string(),
                _ => "{}".into(),
            };
            Some(ToolCall {
                id: new_call_id(),
                kind: "function".into(),
                function: FunctionCall { name: name.into(), arguments },
            })
        })
        .collect();
    // All or nothing: a half-recognised reply is treated as text.
    parsed.into_iter().collect::<Option<Vec<_>>>().unwrap_or_default()
}

/// Makes a model message safe for the agent loop: fills missing tool-call ids and turns tool
/// calls written as text into real ones. Returns true when calls were recovered from text.
fn normalize(message: &mut Message, known: &[&str]) -> bool {
    for call in &mut message.tool_calls {
        if call.id.is_empty() {
            call.id = new_call_id();
        }
    }
    if !message.tool_calls.is_empty() {
        return false;
    }
    let recovered = message.content.as_deref().map(|c| tool_calls_from_text(c, known)).unwrap_or_default();
    if recovered.is_empty() {
        return false;
    }
    message.tool_calls = recovered;
    message.content = None;
    true
}

pub struct Completion {
    pub message: Message,
    pub model: String,
    pub response_id: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub finish_reason: String,
}

pub enum Llm {
    Mock,
    /// `reasoning_tokens`: extra output tokens for a reasoning model's hidden reasoning, on top
    /// of the coworker's `max_output_tokens` (see [`reasoning_budget`]).
    OpenAi { client: reqwest::Client, base_url: String, api_key: String, model: String, reasoning_tokens: u32 },
}

/// Model families that always reason before answering. The server counts their hidden reasoning
/// against the same output limit as the answer, so they get a budget on top of it.
const REASONING_MODELS: &[&str] = &["gpt-oss", "deepseek-r1", "qwq", "magistral", "o1", "o3", "o4"];

/// Extra output tokens for `model`'s reasoning: `LLM_REASONING_TOKENS` when set, else 3,000 for
/// a model that always reasons and 0 for others. Qwen3 can reason but its replies fit the
/// coworker's limit, so it gets none and its eval runs stay comparable.
pub fn reasoning_budget(model: &str) -> u32 {
    if let Some(n) = std::env::var("LLM_REASONING_TOKENS").ok().and_then(|v| v.trim().parse().ok()) {
        return n;
    }
    let name = model.rsplit('/').next().unwrap_or(model).to_lowercase();
    if REASONING_MODELS.iter().any(|f| name.starts_with(f)) { 3000 } else { 0 }
}

/// What one model call may use: the tools in OpenAI function format, and optionally a JSON
/// schema the reply must follow (`response_format: json_schema`, ADR 0008 reply envelope).
pub struct Request<'a> {
    pub messages: &'a [Message],
    pub tools: &'a Value,
    pub response_schema: Option<&'a Value>,
    pub temperature: Option<f64>,
    pub max_output_tokens: Option<u32>,
}

impl Request<'_> {
    fn tool_names(&self) -> Vec<&str> {
        self.tools
            .as_array()
            .map(|a| a.iter().filter_map(|t| t["function"]["name"].as_str()).collect())
            .unwrap_or_default()
    }
}

/// A whole number of seconds from an environment variable, or `default` when unset or invalid.
pub fn env_secs(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

impl Llm {
    pub fn from_env() -> anyhow::Result<Self> {
        let mode = std::env::var("LLM_MODE").unwrap_or_else(|_| "mock".into());
        match mode.as_str() {
            "mock" => Ok(Llm::Mock),
            "openai" => Ok(Llm::OpenAi {
                // Without a timeout a stuck model call would hold its chat (and its slot) forever.
                client: reqwest::Client::builder()
                    .connect_timeout(std::time::Duration::from_secs(10))
                    .timeout(std::time::Duration::from_secs(env_secs("LLM_TIMEOUT_SECS", 120)))
                    .build()
                    .context("building the HTTP client for the model")?,
                base_url: std::env::var("LLM_BASE_URL")
                    .unwrap_or_else(|_| "https://api.openai.com/v1".into())
                    .trim_end_matches('/')
                    .to_string(),
                // Ollama ignores the key but OpenAI-compatible clients must send one.
                api_key: std::env::var("LLM_API_KEY").unwrap_or_else(|_| "ollama".into()),
                model: std::env::var("LLM_MODEL").context("LLM_MODEL is required for LLM_MODE=openai")?,
                reasoning_tokens: reasoning_budget(&std::env::var("LLM_MODEL").unwrap_or_default()),
            }),
            other => bail!("unknown LLM_MODE `{other}` (expected mock|openai)"),
        }
    }

    /// Value for `gen_ai.provider.name`.
    pub fn provider_name(&self) -> &'static str {
        match self {
            Llm::Mock => "mock",
            Llm::OpenAi { .. } => "openai",
        }
    }

    pub fn model(&self) -> String {
        match self {
            Llm::Mock => MOCK_MODEL.into(),
            Llm::OpenAi { model, .. } => model.clone(),
        }
    }

    /// Host and port of the model endpoint, for `server.address` / `server.port`.
    pub fn server(&self) -> Option<(String, u16)> {
        match self {
            Llm::Mock => None,
            Llm::OpenAi { base_url, .. } => {
                let url = reqwest::Url::parse(base_url).ok()?;
                Some((url.host_str()?.to_string(), url.port_or_known_default()?))
            }
        }
    }

    pub async fn complete(&self, req: &Request<'_>) -> anyhow::Result<Completion> {
        match self {
            Llm::Mock => Ok(mock_complete(req)),
            Llm::OpenAi { client, base_url, api_key, model, reasoning_tokens } => {
                let mut body = json!({ "model": model, "messages": req.messages });
                if req.tools.as_array().is_some_and(|a| !a.is_empty()) {
                    body["tools"] = req.tools.clone();
                    body["tool_choice"] = json!("auto");
                }
                if let Some(schema) = req.response_schema {
                    body["response_format"] = json!({
                        "type": "json_schema",
                        "json_schema": { "name": "reply", "strict": true, "schema": schema }
                    });
                }
                if let Some(t) = req.temperature {
                    body["temperature"] = json!(t);
                }
                if let Some(n) = req.max_output_tokens {
                    // The limit covers every generated token, a reasoning model's hidden ones too.
                    body["max_tokens"] = json!(n + reasoning_tokens);
                }
                let resp: Value = client
                    .post(format!("{base_url}/chat/completions"))
                    .bearer_auth(api_key)
                    .json(&body)
                    .send()
                    .await?
                    .error_for_status()?
                    .json()
                    .await?;
                let choice = &resp["choices"][0];
                let mut message: Message =
                    serde_json::from_value(choice["message"].clone()).context("unexpected message shape from model")?;
                let mut finish_reason = choice["finish_reason"].as_str().unwrap_or("stop").to_string();
                if finish_reason == "length" && message.content.as_deref().is_none_or(|c| c.trim().is_empty()) && message.tool_calls.is_empty() {
                    tracing::warn!(max_tokens = %body["max_tokens"], "the model used its whole output limit and wrote nothing (reasoning?)");
                }
                if normalize(&mut message, &req.tool_names()) {
                    tracing::Span::current().set_attribute(genai::TOOL_CALLS_FROM_TEXT, true);
                    tracing::warn!("model wrote its tool call as text; recovered it");
                    finish_reason = "tool_calls".into();
                }
                Ok(Completion {
                    message,
                    model: resp["model"].as_str().unwrap_or(model).to_string(),
                    response_id: resp["id"].as_str().unwrap_or_default().to_string(),
                    input_tokens: resp["usage"]["prompt_tokens"].as_u64().unwrap_or(0),
                    output_tokens: resp["usage"]["completion_tokens"].as_u64().unwrap_or(0),
                    finish_reason,
                })
            }
        }
    }
}


// ---------------------------------------------------------------------------
// Mock model: deterministic, so the plumbing (API, spans, eval report) can be tested offline.
// ---------------------------------------------------------------------------

pub const MOCK_MODEL: &str = "mock-coworker-1";

fn mock_complete(req: &Request<'_>) -> Completion {
    let messages = req.messages;
    let last_user = messages.iter().rposition(|m| m.role == "user");
    let question = last_user.and_then(|i| messages[i].content.clone()).unwrap_or_default();
    let since_user = &messages[last_user.map(|i| i + 1).unwrap_or(0)..];
    let tool_result = since_user.iter().rev().find(|m| m.role == "tool");

    // "use <tool>" in the question makes the mock call that tool once (with no arguments).
    let wanted = req
        .tool_names()
        .into_iter()
        .find(|name| question.to_lowercase().contains(&format!("use {name}")));

    let reply = match (wanted, tool_result) {
        (Some(name), None) => Message {
            role: "assistant".into(),
            content: None,
            tool_calls: vec![ToolCall {
                id: new_call_id(),
                kind: "function".into(),
                function: FunctionCall { name: name.into(), arguments: "{}".into() },
            }],
            tool_call_id: None,
        },
        (_, Some(result)) => answer(req, &format!("Tool result: {}", result.content.as_deref().unwrap_or(""))),
        (None, None) => answer(req, &format!("Mock answer to: {question}")),
    };

    let input_chars: usize = messages.iter().map(|m| m.content.as_deref().unwrap_or("").len()).sum();
    let output_chars = reply.content.as_deref().map(str::len).unwrap_or(40);
    let finish_reason = if reply.tool_calls.is_empty() { "stop" } else { "tool_calls" };
    Completion {
        message: reply,
        model: MOCK_MODEL.into(),
        response_id: format!("mock-{}", uuid::Uuid::new_v4().simple()),
        input_tokens: (input_chars / 4) as u64 + 50,
        output_tokens: (output_chars / 4) as u64 + 1,
        finish_reason: finish_reason.into(),
    }
}

/// A final answer: the reply envelope when a schema was requested, otherwise plain text.
fn answer(req: &Request<'_>, text: &str) -> Message {
    let content = if req.response_schema.is_some() {
        json!({ "answer": text, "cited_sources": [], "named_entities": [], "needs_approval": false }).to_string()
    } else {
        text.to_string()
    };
    Message::text("assistant", content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reasoning_models_get_a_reasoning_budget() {
        // (LLM_REASONING_TOKENS is not set in tests.)
        assert_eq!(reasoning_budget("gpt-oss:latest"), 3000);
        assert_eq!(reasoning_budget("gpt-oss:20b"), 3000);
        assert_eq!(reasoning_budget("deepseek-r1:14b"), 3000);
        assert_eq!(reasoning_budget("library/qwq:32b"), 3000);
        assert_eq!(reasoning_budget("qwen3:14b"), 0, "qwen3 stays as before");
        assert_eq!(reasoning_budget("qwen3:14b-16k"), 0);
        assert_eq!(reasoning_budget("gemma4:12b"), 0);
    }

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
        assert_eq!(m.tool_calls[0].function.arguments, r#"{"service":"api-gateway"}"#);
        assert!(m.tool_calls[0].id.starts_with("call_"));
    }

    #[test]
    fn tool_calls_written_as_text_are_recovered_for_known_tools_only() {
        let tagged = r#"Let me check. <tool_call>{"name": "who_owns", "arguments": {"service": "billing"}}</tool_call>"#;
        let calls = tool_calls_from_text(tagged, &["who_owns"]);
        assert_eq!(calls[0].function.arguments, r#"{"service":"billing"}"#);
        assert!(tool_calls_from_text(tagged, &["search_docs"]).is_empty());

        let mut m = Message::text("assistant", tagged);
        assert!(normalize(&mut m, &["who_owns"]));
        assert_eq!((m.tool_calls.len(), m.content), (1, None));
    }

    #[test]
    fn ordinary_replies_stay_text() {
        assert!(tool_calls_from_text("The owner is team-eng-billing.", &["who_owns"]).is_empty());
        assert!(tool_calls_from_text(r#"{"answer": "x"}"#, &["who_owns"]).is_empty());
    }

    #[test]
    fn the_mock_answers_with_the_envelope_when_a_schema_is_requested() {
        let messages = vec![Message::text("user", "who owns billing?")];
        let tools = json!([]);
        let schema = json!({ "type": "object" });
        let req = Request { messages: &messages, tools: &tools, response_schema: Some(&schema), temperature: None, max_output_tokens: None };
        let reply: Value = serde_json::from_str(mock_complete(&req).message.content.as_deref().unwrap()).unwrap();
        assert_eq!(reply["answer"], "Mock answer to: who owns billing?");
        assert_eq!(reply["cited_sources"], json!([]));
    }
}
