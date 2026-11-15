//! Any OpenAI-compatible Chat Completions endpoint. HTTP failures become typed [`ModelError`]s,
//! so the worker can tell an outage from a broken request (ADR 0009).

use super::text_calls;
use crate::domain::message::{Message, Usage};
use crate::ports::model::{Completion, ModelError, Request};
use anyhow::Context;
use serde_json::{Value, json};
use std::time::Duration;

pub struct OpenAiModel {
    client: reqwest::Client,
    base_url: String,
    api_key: String,
    pub(super) model: String,
    /// Extra output tokens for a reasoning model's hidden reasoning, on top of the coworker's
    /// `max_output_tokens` (see [`reasoning_budget`]).
    reasoning_tokens: u32,
}

/// Model families that always reason before answering. The server counts their hidden reasoning
/// against the same output limit as the answer, so they get a budget on top of it.
const REASONING_MODELS: &[&str] = &[
    "gpt-oss",
    "deepseek-r1",
    "qwq",
    "magistral",
    "o1",
    "o3",
    "o4",
];

/// Extra output tokens for `model`'s reasoning (when `LLM_REASONING_TOKENS` isn't set): 3,000 for
/// a model that always reasons and 0 for others. Qwen3 can reason but its replies fit the
/// coworker's limit, so it gets none and its eval runs stay comparable.
pub fn reasoning_budget(model: &str) -> u32 {
    let name = model.rsplit('/').next().unwrap_or(model).to_lowercase();
    if REASONING_MODELS.iter().any(|f| name.starts_with(f)) {
        3000
    } else {
        0
    }
}

/// A reqwest error as a [`ModelError`].
fn classify(e: &reqwest::Error) -> ModelError {
    let message = e.to_string();
    if e.is_timeout() {
        ModelError::Timeout(message)
    } else if let Some(status) = e.status() {
        ModelError::Status {
            code: status.as_u16(),
            message,
        }
    } else if e.is_connect() || e.is_request() {
        ModelError::Unreachable(message)
    } else if e.is_decode() || e.is_body() {
        ModelError::BadResponse(message)
    } else {
        ModelError::Unreachable(message)
    }
}

impl OpenAiModel {
    pub fn new(
        base_url: String,
        api_key: String,
        model: String,
        timeout: Duration,
        reasoning_tokens: u32,
    ) -> anyhow::Result<Self> {
        // Without a timeout a stuck model call would hold its chat (and its slot) forever.
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(timeout)
            .build()
            .context("building the HTTP client for the model")?;
        Ok(OpenAiModel {
            client,
            base_url,
            api_key,
            model,
            reasoning_tokens,
        })
    }

    pub fn server(&self) -> Option<(String, u16)> {
        let url = reqwest::Url::parse(&self.base_url).ok()?;
        Some((url.host_str()?.to_string(), url.port_or_known_default()?))
    }

    pub async fn complete(&self, req: &Request<'_>) -> Result<Completion, ModelError> {
        let body = self.request_body(req);
        let resp = self.post(&body).await?;
        self.completion(&resp, req)
    }

    /// The Chat Completions request: tools when there are any, the reply schema when asked for.
    fn request_body(&self, req: &Request<'_>) -> Value {
        let mut body = json!({ "model": self.model, "messages": req.messages });
        if req.tools.as_array().is_some_and(|a| !a.is_empty()) {
            body["tools"] = req.tools.clone();
            body["tool_choice"] = json!("auto");
        }
        if let Some(schema) = req.response_schema {
            body["response_format"] = json!({ "type": "json_schema", "json_schema": { "name": "reply", "strict": true, "schema": schema } });
        }
        if let Some(t) = req.temperature {
            body["temperature"] = json!(t);
        }
        if let Some(n) = req.max_output_tokens {
            // The limit covers every generated token, a reasoning model's hidden ones too.
            body["max_tokens"] = json!(n + self.reasoning_tokens);
        }
        body
    }

    /// Sends the request; every failure becomes a typed [`ModelError`].
    async fn post(&self, body: &Value) -> Result<Value, ModelError> {
        let resp = self
            .client
            .post(format!("{}/chat/completions", self.base_url))
            .bearer_auth(&self.api_key)
            .json(body)
            .send()
            .await
            .map_err(|e| classify(&e))?;
        let status = resp.status();
        if !status.is_success() {
            // The server's own explanation (e.g. "model not found", "context length exceeded").
            let body = resp.text().await.unwrap_or_default();
            let message = format!("{status}: {}", body.chars().take(300).collect::<String>());
            return Err(ModelError::Status {
                code: status.as_u16(),
                message,
            });
        }
        resp.json().await.map_err(|e| classify(&e))
    }

    /// The first choice as a [`Completion`], with tool calls written as text recovered.
    fn completion(&self, resp: &Value, req: &Request<'_>) -> Result<Completion, ModelError> {
        let choice = &resp["choices"][0];
        let mut message: Message = serde_json::from_value(choice["message"].clone())
            .map_err(|e| ModelError::BadResponse(format!("unexpected message shape: {e}")))?;
        let mut finish_reason = choice["finish_reason"]
            .as_str()
            .unwrap_or("stop")
            .to_string();
        if finish_reason == "length"
            && message
                .content
                .as_deref()
                .is_none_or(|c| c.trim().is_empty())
            && message.tool_calls.is_empty()
        {
            tracing::warn!(max_tokens = ?req.max_output_tokens.map(|n| n + self.reasoning_tokens), "the model used its whole output limit and wrote nothing (reasoning?)");
        }
        let tool_calls_from_text = text_calls::normalize(&mut message, &req.tool_names());
        if tool_calls_from_text {
            tracing::warn!("model wrote its tool call as text; recovered it");
            finish_reason = "tool_calls".into();
        }
        Ok(Completion {
            message,
            model: resp["model"].as_str().unwrap_or(&self.model).to_string(),
            response_id: resp["id"].as_str().unwrap_or_default().to_string(),
            usage: Usage {
                input: resp["usage"]["prompt_tokens"].as_u64().unwrap_or(0),
                output: resp["usage"]["completion_tokens"].as_u64().unwrap_or(0),
            },
            finish_reason,
            tool_calls_from_text,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reasoning_models_get_a_reasoning_budget() {
        assert_eq!(reasoning_budget("gpt-oss:latest"), 3000);
        assert_eq!(reasoning_budget("gpt-oss:20b"), 3000);
        assert_eq!(reasoning_budget("deepseek-r1:14b"), 3000);
        assert_eq!(reasoning_budget("library/qwq:32b"), 3000);
        assert_eq!(reasoning_budget("qwen3:14b"), 0, "qwen3 stays as before");
        assert_eq!(reasoning_budget("qwen3:14b-16k"), 0);
        assert_eq!(reasoning_budget("gemma4:12b"), 0);
    }

    #[tokio::test]
    async fn an_unreachable_model_is_an_outage_and_a_bad_status_is_not() {
        // Nothing listens on port 1.
        let down = OpenAiModel::new(
            "http://127.0.0.1:1/v1".into(),
            "k".into(),
            "m".into(),
            Duration::from_secs(5),
            0,
        )
        .unwrap();
        let messages = vec![Message::user("hi")];
        let tools = json!([]);
        let req = Request {
            messages: &messages,
            tools: &tools,
            response_schema: None,
            temperature: None,
            max_output_tokens: None,
        };
        let e = down.complete(&req).await.err().unwrap();
        assert!(matches!(e, ModelError::Unreachable(_)), "{e:?}");
        assert!(e.is_outage());
    }
}
