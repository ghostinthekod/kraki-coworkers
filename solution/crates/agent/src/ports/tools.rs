//! Tools: what a coworker can do, behind one interface.
//!
//! * [`Tool`]: name, description, JSON-schema parameters and an async `call`. The future is boxed
//!   by hand because the registry holds tools as `dyn Tool`, and `async fn` in a trait can't be
//!   used through `dyn`.
//! * [`ToolResult`] (from `coworker_core::mcp`): Ok / Rejected / Invalid call (GLOSSARY.md,
//!   ADR 0008 stage G3) plus the [`Source`] records the call read.
//! * [`Registry`]: the tools one run may use, as OpenAI function definitions for the model.

pub use coworker_core::mcp::{Outcome, ToolResult};
pub use coworker_core::source::Source;
use serde_json::{Value, json};
use std::future::Future;
use std::pin::Pin;

pub type ToolFuture<'a> = Pin<Box<dyn Future<Output = ToolResult> + Send + 'a>>;

pub trait Tool: Send + Sync {
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    /// JSON schema of the arguments object.
    fn parameters(&self) -> Value;
    fn call<'a>(&'a self, args: Value) -> ToolFuture<'a>;
}

#[derive(Default)]
pub struct Registry {
    tools: Vec<Box<dyn Tool>>,
}

impl Registry {
    pub fn new(tools: Vec<Box<dyn Tool>>) -> Self {
        Registry { tools }
    }

    pub fn get(&self, name: &str) -> Option<&dyn Tool> {
        self.tools
            .iter()
            .find(|t| t.name() == name)
            .map(AsRef::as_ref)
    }

    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    /// The tools' names, for the guardrails that keep them out of replies.
    pub fn names(&self) -> Vec<&str> {
        self.tools.iter().map(|t| t.name()).collect()
    }

    /// The tools in OpenAI function-calling format, for the model.
    pub fn definitions(&self) -> Value {
        Value::Array(
            self.tools
                .iter()
                .map(|t| json!({ "type": "function", "function": { "name": t.name(), "description": t.description(), "parameters": t.parameters() } }))
                .collect(),
        )
    }

    /// Runs one call: unknown tools and unparsable arguments are invalid calls.
    pub async fn run(&self, name: &str, arguments: &str) -> ToolResult {
        let Some(tool) = self.get(name) else {
            return ToolResult::invalid(format!("unknown tool `{name}`"));
        };
        match serde_json::from_str::<Value>(if arguments.trim().is_empty() {
            "{}"
        } else {
            arguments
        }) {
            Ok(args @ Value::Object(_)) => tool.call(args).await,
            Ok(_) => ToolResult::invalid("arguments must be a JSON object"),
            Err(e) => ToolResult::invalid(format!("arguments are not valid JSON: {e}")),
        }
    }
}

#[cfg(test)]
pub mod test_tools {
    use super::*;

    /// A tool for tests: echoes its arguments and reports one source.
    pub struct Echo;

    impl Tool for Echo {
        fn name(&self) -> &str {
            "echo"
        }
        fn description(&self) -> &str {
            "Returns its arguments."
        }
        fn parameters(&self) -> Value {
            json!({ "type": "object", "properties": {}, "additionalProperties": true })
        }
        fn call<'a>(&'a self, args: Value) -> ToolFuture<'a> {
            Box::pin(std::future::ready(echo(args)))
        }
    }

    fn echo(args: Value) -> ToolResult {
        let source = Source {
            id: "test:1".into(),
            system: "test".into(),
            url: "http://example.test/1".into(),
            title: "Test source".into(),
            updated_at: Some("2024-01-01".into()),
            restriction: "public".into(),
            stale: true,
        };
        ToolResult::ok(args, vec![source])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unknown_tools_and_bad_arguments_are_invalid_calls() {
        let reg = Registry::new(vec![Box::new(test_tools::Echo)]);
        assert_eq!(reg.run("nope", "{}").await.kind(), "invalid_call");
        assert_eq!(reg.run("echo", "[1]").await.kind(), "invalid_call");
        assert_eq!(reg.run("echo", "{oops").await.kind(), "invalid_call");
        let ok = reg.run("echo", r#"{"a":1}"#).await;
        assert_eq!((ok.kind(), ok.sources.len()), ("ok", 1));
        assert_eq!(reg.names(), vec!["echo"]);
    }
}
