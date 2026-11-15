//! The subset of MCP (Model Context Protocol, JSON-RPC 2.0 over HTTP POST) the gateway and the
//! MCP servers speak: `initialize`, `tools/list`, `tools/call`. Responses are plain JSON
//! (`application/json`), which the Streamable HTTP transport allows.
//!
//! Tool results carry our outcome model (ADR 0008 stage G3) in `structuredContent`:
//! `{ outcome: ok|rejected|invalid_call, result?, reason?, sources: [Source] }`.

use crate::source::Source;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const PROTOCOL_VERSION: &str = "2025-06-18";

#[derive(Debug, Deserialize, Serialize)]
pub struct Request {
    pub jsonrpc: String,
    #[serde(default)]
    pub id: Value,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

impl Request {
    pub fn new(id: u64, method: &str, params: Value) -> Self {
        Request { jsonrpc: "2.0".into(), id: json!(id), method: method.into(), params }
    }
}

pub fn ok(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

pub fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
/// Server-defined: the run token is missing, invalid or expired.
pub const UNAUTHORIZED: i64 = -32001;
/// Server-defined: the call couldn't be recorded in the audit log, so it wasn't made (ADR 0013).
/// The caller retries later; it is an outage, not a refusal.
pub const UNAVAILABLE: i64 = -32003;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
}

/// A tool call's outcome (GLOSSARY.md): the tool worked (`Ok`), worked and said no (`Rejected`),
/// or was misused by the model (`InvalidCall`).
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Ok(Value),
    Rejected(String),
    InvalidCall(String),
}

#[derive(Clone, Debug)]
pub struct ToolResult {
    pub outcome: Outcome,
    pub sources: Vec<Source>,
}

impl ToolResult {
    pub fn ok(result: Value, sources: Vec<Source>) -> Self {
        ToolResult { outcome: Outcome::Ok(result), sources }
    }
    pub fn rejected(reason: impl Into<String>) -> Self {
        ToolResult { outcome: Outcome::Rejected(reason.into()), sources: vec![] }
    }
    pub fn invalid(reason: impl Into<String>) -> Self {
        ToolResult { outcome: Outcome::InvalidCall(reason.into()), sources: vec![] }
    }

    pub fn kind(&self) -> &'static str {
        match self.outcome {
            Outcome::Ok(_) => "ok",
            Outcome::Rejected(_) => "rejected",
            Outcome::InvalidCall(_) => "invalid_call",
        }
    }

    /// The MCP `tools/call` result.
    pub fn to_mcp(&self) -> Value {
        let structured = match &self.outcome {
            Outcome::Ok(v) => json!({ "outcome": "ok", "result": v, "sources": self.sources }),
            Outcome::Rejected(r) => json!({ "outcome": "rejected", "reason": r, "sources": self.sources }),
            Outcome::InvalidCall(r) => json!({ "outcome": "invalid_call", "reason": r, "sources": self.sources }),
        };
        json!({
            "content": [{ "type": "text", "text": structured.to_string() }],
            "structuredContent": structured,
            "isError": matches!(self.outcome, Outcome::InvalidCall(_)),
        })
    }

    /// Reads a `tools/call` result back (inverse of [`ToolResult::to_mcp`]).
    pub fn from_mcp(result: &Value) -> Self {
        let s = &result["structuredContent"];
        let sources: Vec<Source> = serde_json::from_value(s["sources"].clone()).unwrap_or_default();
        let reason = s["reason"].as_str().unwrap_or("no reason given").to_string();
        let outcome = match s["outcome"].as_str() {
            Some("ok") => Outcome::Ok(s["result"].clone()),
            Some("rejected") => Outcome::Rejected(reason),
            Some("invalid_call") => Outcome::InvalidCall(reason),
            _ => Outcome::InvalidCall("tool returned no structured outcome".into()),
        };
        ToolResult { outcome, sources }
    }

    /// The tool message content the model sees: the outcome plus each source's id, title, date
    /// and stale flag (so it can cite ids and flag old content), never internal fields.
    pub fn to_model_message(&self) -> Value {
        let sources: Vec<Value> = self
            .sources
            .iter()
            .map(|s| json!({ "id": s.id, "title": s.title, "updated_at": s.updated_at, "stale": s.stale }))
            .collect();
        match &self.outcome {
            Outcome::Ok(v) => json!({ "result": v, "sources": sources }),
            Outcome::Rejected(r) => json!({ "rejected": r }),
            Outcome::InvalidCall(r) => json!({ "invalid_call": r }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_results_round_trip_through_mcp() {
        let src = Source {
            id: "bookstack:page:32".into(),
            system: "bookstack".into(),
            url: "http://localhost:6875/books/it/page/buying-a-new-saas-tool".into(),
            title: "Buying a new SaaS tool".into(),
            updated_at: Some("2026-09-21".into()),
            restriction: "public".into(),
            stale: false,
        };
        let r = ToolResult::ok(json!({ "text": "Procurement + security review" }), vec![src.clone()]);
        let back = ToolResult::from_mcp(&r.to_mcp());
        assert_eq!(back.outcome, r.outcome);
        assert_eq!(back.sources, vec![src]);
        let rej = ToolResult::from_mcp(&ToolResult::rejected("off limits").to_mcp());
        assert_eq!(rej.outcome, Outcome::Rejected("off limits".into()));
    }
}
