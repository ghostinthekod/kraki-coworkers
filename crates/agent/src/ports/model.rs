//! A chat model: one call in, one message out. Errors are typed, so callers can tell an outage
//! (retry later) from a broken request (count a failure). ADR 0009 counts "model unreachable,
//! timeout, 502/503" as unavailable.

use crate::domain::message::{Message, Usage};
use serde_json::Value;
use std::future::Future;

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
    /// The names of the tools on offer.
    pub fn tool_names(&self) -> Vec<&str> {
        self.tools
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|t| t["function"]["name"].as_str())
                    .collect()
            })
            .unwrap_or_default()
    }
}

pub struct Completion {
    pub message: Message,
    pub model: String,
    pub response_id: String,
    pub usage: Usage,
    pub finish_reason: String,
    /// The model wrote its tool call(s) as text and they were recovered.
    pub tool_calls_from_text: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelError {
    /// No connection: refused, DNS, TLS.
    Unreachable(String),
    /// The call took longer than its timeout.
    Timeout(String),
    /// The server answered with an error status.
    Status { code: u16, message: String },
    /// The server answered 2xx, but not with a usable completion.
    BadResponse(String),
}

impl ModelError {
    /// An outage: the same request is likely to work later. Not a fault of the job.
    pub fn is_outage(&self) -> bool {
        match self {
            ModelError::Unreachable(_) | ModelError::Timeout(_) => true,
            // Overloaded (429) or a proxy/gateway in front of the model is down (502-504).
            ModelError::Status { code, .. } => matches!(code, 429 | 502 | 503 | 504),
            ModelError::BadResponse(_) => false,
        }
    }

    /// Short machine name, for `error.type` on spans.
    pub fn kind(&self) -> &'static str {
        match self {
            ModelError::Unreachable(_) => "model_unreachable",
            ModelError::Timeout(_) => "model_timeout",
            ModelError::Status { .. } => "model_status",
            ModelError::BadResponse(_) => "model_bad_response",
        }
    }
}

impl std::fmt::Display for ModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ModelError::Unreachable(m) => write!(f, "model unreachable: {m}"),
            ModelError::Timeout(m) => write!(f, "model timed out: {m}"),
            ModelError::Status { code, message } => write!(f, "model answered {code}: {message}"),
            ModelError::BadResponse(m) => write!(f, "unusable model response: {m}"),
        }
    }
}

impl std::error::Error for ModelError {}

/// A chat model backend (ADR 0008: only openly licensed models; docs/models.md).
pub trait ChatModel: Send + Sync {
    /// Value for `gen_ai.provider.name`.
    fn provider_name(&self) -> &'static str;
    fn model(&self) -> String;
    /// Host and port of the endpoint, for `server.address` / `server.port`.
    fn server(&self) -> Option<(String, u16)>;
    fn complete(
        &self,
        req: &Request<'_>,
    ) -> impl Future<Output = Result<Completion, ModelError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outages_are_unreachable_timeouts_and_overload_not_bad_requests() {
        let status = |code| ModelError::Status {
            code,
            message: String::new(),
        };
        for e in [
            ModelError::Unreachable("refused".into()),
            ModelError::Timeout("120 s".into()),
            status(429),
            status(502),
            status(503),
            status(504),
        ] {
            assert!(e.is_outage(), "{e}");
        }
        for e in [
            status(400),
            status(404),
            status(500),
            ModelError::BadResponse("no choices".into()),
        ] {
            assert!(!e.is_outage(), "{e}");
        }
    }
}
