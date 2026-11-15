//! Model backends.
//!
//! * `openai`: any OpenAI-compatible Chat Completions endpoint (Ollama, vLLM, LiteLLM...).
//!   Only openly licensed models (ADR 0008, docs/models.md).
//! * `mock`: a deterministic stand-in, so the API, spans and eval plumbing run with no model at
//!   all. It calls a tool when the question names one (`use <tool>`), otherwise it answers with
//!   a fixed text.

mod mock;
mod openai;
mod text_calls;

pub use mock::MOCK_MODEL;
pub use openai::{OpenAiModel, reasoning_budget};

use crate::ports::model::{ChatModel, Completion, ModelError, Request};
use crate::settings::LlmSettings;

pub enum Llm {
    Mock,
    OpenAi(OpenAiModel),
}

impl Llm {
    pub fn from_settings(settings: &LlmSettings) -> anyhow::Result<Self> {
        Ok(match settings {
            LlmSettings::Mock => Llm::Mock,
            LlmSettings::OpenAi {
                base_url,
                api_key,
                model,
                timeout,
                reasoning_tokens,
            } => Llm::OpenAi(OpenAiModel::new(
                base_url.clone(),
                api_key.clone(),
                model.clone(),
                *timeout,
                reasoning_tokens.unwrap_or_else(|| reasoning_budget(model)),
            )?),
        })
    }
}

impl ChatModel for Llm {
    fn provider_name(&self) -> &'static str {
        match self {
            Llm::Mock => "mock",
            Llm::OpenAi(_) => "openai",
        }
    }

    fn model(&self) -> String {
        match self {
            Llm::Mock => MOCK_MODEL.into(),
            Llm::OpenAi(m) => m.model.clone(),
        }
    }

    fn server(&self) -> Option<(String, u16)> {
        match self {
            Llm::Mock => None,
            Llm::OpenAi(m) => m.server(),
        }
    }

    async fn complete(&self, req: &Request<'_>) -> Result<Completion, ModelError> {
        match self {
            Llm::Mock => Ok(mock::complete(req)),
            Llm::OpenAi(m) => m.complete(req).await,
        }
    }
}
