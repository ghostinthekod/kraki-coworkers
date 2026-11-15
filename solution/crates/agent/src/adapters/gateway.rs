//! Tools through the gateway (ADR 0001): the definitions come from its `tools/list` (already
//! filtered by the coworker's scope) and every call goes through its `tools/call` with the run's
//! token. The agent holds no keys to Foo's systems.

use crate::observability::current_traceparent;
use crate::ports::tools::{Registry, Tool, ToolFuture, ToolResult};
use coworker_core::eval;
use coworker_core::mcp::{self, ToolDef};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Why the gateway gave no result.
#[derive(Debug)]
pub enum GatewayError {
    /// Not reachable, or its answer wasn't the expected JSON. The detail is for the log.
    Unreachable(String),
    /// The audit log was down, so the gateway made no call (ADR 0013); try again later.
    AuditUnavailable(String),
    /// The gateway said no (scope, token, coworker state); its message explains why.
    Refused(String),
}

impl std::fmt::Display for GatewayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GatewayError::Unreachable(e)
            | GatewayError::AuditUnavailable(e)
            | GatewayError::Refused(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for GatewayError {}

fn unreachable(e: reqwest::Error) -> GatewayError {
    GatewayError::Unreachable(format!("gateway unreachable: {e}"))
}

/// The gateway's MCP endpoint, called with one run's token.
#[derive(Clone)]
pub struct Gateway {
    http: reqwest::Client,
    url: String,
    token: String,
    /// W3C traceparent of the run's caller, used when no span is current.
    traceparent: Option<String>,
    /// Set when the gateway couldn't record a call in the audit log and didn't make it
    /// (ADR 0013). The run's answer is then thrown away and the job tried again later.
    audit_unavailable: Arc<AtomicBool>,
}

impl Gateway {
    pub fn new(
        http: reqwest::Client,
        url: String,
        token: String,
        traceparent: Option<String>,
    ) -> Self {
        Gateway {
            http,
            url,
            token,
            traceparent,
            audit_unavailable: Arc::default(),
        }
    }

    pub fn audit_failed(&self) -> bool {
        self.audit_unavailable.load(Ordering::SeqCst)
    }

    async fn rpc(&self, method: &str, params: Value) -> Result<Value, GatewayError> {
        let mut req = self
            .http
            .post(&self.url)
            .bearer_auth(&self.token)
            .json(&mcp::Request::new(1, method, params));
        // The current span (execute_tool) parents the gateway's span; else the caller's trace.
        if let Some(tp) = current_traceparent().or_else(|| self.traceparent.clone()) {
            req = req.header("traceparent", tp);
        }
        let v: Value = req
            .send()
            .await
            .map_err(unreachable)?
            .json()
            .await
            .map_err(unreachable)?;
        let Some(err) = v.get("error") else {
            return Ok(v["result"].clone());
        };
        let message = err["message"]
            .as_str()
            .unwrap_or("gateway error")
            .to_string();
        if err["code"].as_i64() == Some(mcp::UNAVAILABLE) {
            self.audit_unavailable.store(true, Ordering::SeqCst);
            return Err(GatewayError::AuditUnavailable(message));
        }
        Err(GatewayError::Refused(message))
    }
}

struct GatewayTool {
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
        Box::pin(self.call_tool(args))
    }
}

impl GatewayTool {
    /// One `tools/call` through the gateway; a refusal or failure is a rejected result.
    async fn call_tool(&self, args: Value) -> ToolResult {
        let params = json!({ "name": self.def.name, "arguments": args });
        match self.gateway.rpc("tools/call", params).await {
            Ok(result) => ToolResult::from_mcp(&result),
            Err(e) => ToolResult::rejected(format!("the gateway refused or failed the call: {e}")),
        }
    }
}

/// The tools this run's token allows, from the gateway's `tools/list`.
pub async fn registry(gateway: &Gateway) -> Result<Registry, GatewayError> {
    let result = gateway.rpc("tools/list", json!({})).await?;
    let defs: Vec<ToolDef> = serde_json::from_value(result["tools"].clone())
        .map_err(|e| GatewayError::Unreachable(format!("tools/list answered no tool list: {e}")))?;
    Ok(Registry::new(
        defs.into_iter()
            .map(|def| {
                Box::new(GatewayTool {
                    def,
                    gateway: gateway.clone(),
                }) as Box<dyn Tool>
            })
            .collect(),
    ))
}

/// What the gateway's run token service returns for a signed eval context.
#[derive(Deserialize)]
struct EvalToken {
    #[serde(default)]
    token: String,
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

/// A run token for a signed eval context (ADR 0001, 0005), and the tools it allows.
pub struct EvalTools {
    pub registry: Registry,
    pub gateway: Gateway,
    pub run_id: Option<String>,
}

pub async fn eval_tools(
    http: &reqwest::Client,
    gateway_url: &str,
    context: &str,
    signature: &str,
    traceparent: Option<String>,
) -> Result<EvalTools, GatewayError> {
    let resp = http
        .post(format!("{gateway_url}/tokens"))
        .header("traceparent", traceparent.clone().unwrap_or_default())
        .header(eval::CONTEXT_HEADER, context)
        .header(eval::SIGNATURE_HEADER, signature)
        .send()
        .await
        .map_err(unreachable)?;
    let status = resp.status();
    let body: EvalToken = resp
        .json()
        .await
        .map_err(|e| GatewayError::Unreachable(format!("gateway answered no token JSON: {e}")))?;
    if !status.is_success() || body.token.is_empty() {
        let why = body.error.unwrap_or_else(|| "no token in the reply".into());
        return Err(GatewayError::Refused(format!(
            "gateway refused a run token: {why}"
        )));
    }
    let gateway = Gateway::new(
        http.clone(),
        format!("{gateway_url}/mcp"),
        body.token,
        traceparent,
    );
    let registry = registry(&gateway).await?;
    Ok(EvalTools {
        registry,
        gateway,
        run_id: body.run_id,
    })
}
