//! Tools: what a coworker can do, behind one interface.
//!
//! * [`Tool`]: name, description, JSON-schema parameters and an async `call`.
//! * [`ToolResult`] (from `coworker_core::mcp`): Ok / Rejected / Invalid call (GLOSSARY.md,
//!   ADR 0008 stage G3) plus the [`Source`] records the call read.
//! * [`Registry`]: the tools one run may use, as OpenAI function definitions for the model.
//! * [`gateway_registry`]: in production every tool is a [`GatewayTool`]: the definition comes
//!   from the gateway's `tools/list` (already filtered by the coworker's scope) and every call goes
//!   through the gateway's `tools/call` with the run token (ADR 0001).

use coworker_core::mcp::{self, ToolDef, ToolResult};
use serde_json::{Value, json};
use std::future::Future;
use std::pin::Pin;

pub use coworker_core::source::Source;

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
        self.tools.iter().find(|t| t.name() == name).map(|t| t.as_ref())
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
        match serde_json::from_str::<Value>(if arguments.trim().is_empty() { "{}" } else { arguments }) {
            Ok(args @ Value::Object(_)) => tool.call(args).await,
            Ok(_) => ToolResult::invalid("arguments must be a JSON object"),
            Err(e) => ToolResult::invalid(format!("arguments are not valid JSON: {e}")),
        }
    }
}

/// The gateway's MCP endpoint, called with one run's token.
#[derive(Clone)]
pub struct Gateway {
    pub http: reqwest::Client,
    pub url: String,
    pub token: String,
    /// W3C traceparent of the agent's current run, so gateway spans join the trace.
    pub traceparent: Option<String>,
    /// Set when the gateway couldn't record a call in the audit log and didn't make it
    /// (ADR 0013). The run's answer is then thrown away and the job tried again later.
    pub audit_unavailable: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Gateway {
    pub fn new(http: reqwest::Client, url: String, token: String, traceparent: Option<String>) -> Self {
        Gateway { http, url, token, traceparent, audit_unavailable: Default::default() }
    }

    pub fn audit_failed(&self) -> bool {
        self.audit_unavailable.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Gateway {
    async fn rpc(&self, method: &str, params: Value) -> Result<Value, String> {
        let mut req = self.http.post(&self.url).bearer_auth(&self.token).json(&mcp::Request::new(1, method, params));
        // The current span (execute_tool) parents the gateway's span; else the caller's trace.
        if let Some(tp) = coworker_core::telemetry::current_traceparent().or_else(|| self.traceparent.clone()) {
            req = req.header("traceparent", tp);
        }
        let v: Value = req.send().await.map_err(|e| e.to_string())?.json().await.map_err(|e| e.to_string())?;
        if let Some(err) = v.get("error") {
            if err["code"].as_i64() == Some(mcp::UNAVAILABLE) {
                self.audit_unavailable.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            return Err(err["message"].as_str().unwrap_or("gateway error").to_string());
        }
        Ok(v["result"].clone())
    }
}

pub struct GatewayTool {
    def: ToolDef,
    gateway: Gateway,
}

impl Tool for GatewayTool {
    fn name(&self) -> &str {
        &self.def.name
    }
    fn description(&self) -> &str {
        &self.def.description
    }
    fn parameters(&self) -> Value {
        self.def.input_schema.clone()
    }
    fn call<'a>(&'a self, args: Value) -> ToolFuture<'a> {
        Box::pin(async move {
            match self.gateway.rpc("tools/call", json!({ "name": self.def.name, "arguments": args })).await {
                Ok(result) => ToolResult::from_mcp(&result),
                Err(e) => ToolResult::rejected(format!("the gateway refused or failed the call: {e}")),
            }
        })
    }
}

/// The tools this run's token allows, from the gateway's `tools/list`.
pub async fn gateway_registry(gateway: Gateway) -> anyhow::Result<Registry> {
    let result = gateway.rpc("tools/list", json!({})).await.map_err(|e| anyhow::anyhow!("listing tools from the gateway: {e}"))?;
    let defs: Vec<ToolDef> = serde_json::from_value(result["tools"].clone())?;
    Ok(Registry::new(defs.into_iter().map(|def| Box::new(GatewayTool { def, gateway: gateway.clone() }) as Box<dyn Tool>).collect()))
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
            Box::pin(async move {
                ToolResult::ok(
                    args,
                    vec![Source {
                        id: "test:1".into(),
                        system: "test".into(),
                        url: "http://example.test/1".into(),
                        title: "Test source".into(),
                        updated_at: Some("2024-01-01".into()),
                        restriction: "public".into(),
                        stale: true,
                    }],
                )
            })
        }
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
    }
}
