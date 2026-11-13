//! Tools: what a coworker can do, behind one interface.
//!
//! * [`Tool`]: name, description, JSON-schema parameters and an async `call`.
//! * [`Outcome`]: Ok / Rejected / Invalid call (GLOSSARY.md, ADR 0008 stage G3). A *rejection*
//!   is the tool working correctly and saying no (out of scope, off limits); only an *invalid
//!   call* (the model misused the tool) is an error.
//! * [`Registry`]: the tools one coworker may use, as OpenAI function definitions for the model.
//!
//! Phase 0 ships no Foo tools; phase 1 adds the gateway-backed ones (docs/tickets/P1-08).

use crate::context::RunContext;
use serde::Serialize;
use serde_json::{Value, json};
use std::future::Future;
use std::pin::Pin;

// Phase 0 has no tools yet, so only `InvalidCall` is built outside tests (docs/tickets/P1-08).
#[allow(dead_code)]
pub enum Outcome {
    Ok(Value),
    Rejected(String),
    InvalidCall(String),
}

impl Outcome {
    pub fn kind(&self) -> &'static str {
        match self {
            Outcome::Ok(_) => "ok",
            Outcome::Rejected(_) => "rejected",
            Outcome::InvalidCall(_) => "invalid_call",
        }
    }

    /// The tool message content the model sees.
    pub fn to_message(&self) -> Value {
        match self {
            Outcome::Ok(v) => json!({ "result": v }),
            Outcome::Rejected(reason) => json!({ "rejected": reason }),
            Outcome::InvalidCall(reason) => json!({ "invalid_call": reason }),
        }
    }
}

/// Where a piece of content came from (ADR 0005 `x_agent.sources`, ADR 0008 grounding).
/// Tools add one per document or record they read.
#[derive(Clone, Debug, Serialize)]
pub struct Source {
    pub id: String,
    pub system: String,
    pub url: String,
    pub title: String,
    pub updated_at: Option<String>,
    pub restriction: String,
    pub stale: bool,
}

/// What a tool call returns: the outcome for the model, plus the sources it read.
pub struct ToolResult {
    pub outcome: Outcome,
    pub sources: Vec<Source>,
}

impl From<Outcome> for ToolResult {
    fn from(outcome: Outcome) -> Self {
        ToolResult { outcome, sources: vec![] }
    }
}

pub type ToolFuture<'a> = Pin<Box<dyn Future<Output = ToolResult> + Send + 'a>>;

pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    /// JSON schema of the arguments object.
    fn parameters(&self) -> Value;
    fn call<'a>(&'a self, ctx: &'a RunContext, args: Value) -> ToolFuture<'a>;
}

#[derive(Default)]
pub struct Registry {
    tools: Vec<Box<dyn Tool>>,
}

impl Registry {
    #[allow(dead_code)] // used once phase 1 registers tools (docs/tickets/P1-08)
    pub fn new(tools: Vec<Box<dyn Tool>>) -> Self {
        Registry { tools }
    }

    pub fn get(&self, name: &str) -> Option<&dyn Tool> {
        self.tools.iter().find(|t| t.name() == name).map(|t| t.as_ref())
    }

    /// The tools in OpenAI function-calling format, for the model.
    pub fn definitions(&self) -> Value {
        Value::Array(
            self.tools
                .iter()
                .map(|t| {
                    json!({
                        "type": "function",
                        "function": { "name": t.name(), "description": t.description(), "parameters": t.parameters() }
                    })
                })
                .collect(),
        )
    }

    /// Runs one call: unknown tools and unparsable arguments are invalid calls.
    pub async fn run(&self, ctx: &RunContext, name: &str, arguments: &str) -> ToolResult {
        let Some(tool) = self.get(name) else {
            return Outcome::InvalidCall(format!("unknown tool `{name}`")).into();
        };
        match serde_json::from_str::<Value>(if arguments.trim().is_empty() { "{}" } else { arguments }) {
            Ok(args @ Value::Object(_)) => tool.call(ctx, args).await,
            Ok(_) => Outcome::InvalidCall("arguments must be a JSON object".into()).into(),
            Err(e) => Outcome::InvalidCall(format!("arguments are not valid JSON: {e}")).into(),
        }
    }
}

#[cfg(test)]
pub mod test_tools {
    use super::*;

    /// A tool for tests: echoes its arguments and reports one source.
    pub struct Echo;

    impl Tool for Echo {
        fn name(&self) -> &'static str {
            "echo"
        }
        fn description(&self) -> &'static str {
            "Returns its arguments."
        }
        fn parameters(&self) -> Value {
            json!({ "type": "object", "properties": {}, "additionalProperties": true })
        }
        fn call<'a>(&'a self, _ctx: &'a RunContext, args: Value) -> ToolFuture<'a> {
            Box::pin(async move {
                ToolResult {
                    outcome: Outcome::Ok(args),
                    sources: vec![Source {
                        id: "test:1".into(),
                        system: "test".into(),
                        url: "http://example.test/1".into(),
                        title: "Test source".into(),
                        updated_at: None,
                        restriction: "public".into(),
                        stale: false,
                    }],
                }
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::RunContext;

    #[tokio::test]
    async fn unknown_tools_and_bad_arguments_are_invalid_calls() {
        let reg = Registry::new(vec![Box::new(test_tools::Echo)]);
        let ctx = RunContext::anonymous("eng-api-gateway");
        assert_eq!(reg.run(&ctx, "nope", "{}").await.outcome.kind(), "invalid_call");
        assert_eq!(reg.run(&ctx, "echo", "[1]").await.outcome.kind(), "invalid_call");
        assert_eq!(reg.run(&ctx, "echo", "{oops").await.outcome.kind(), "invalid_call");
        let ok = reg.run(&ctx, "echo", r#"{"a":1}"#).await;
        assert_eq!((ok.outcome.kind(), ok.sources.len()), ("ok", 1));
    }
}
