//! The `/mcp` endpoint: verifies the run token and hands tool calls to the system.

use crate::System;
use axum::{Json, Router, extract::State, http::HeaderMap, routing::get, routing::post};
use coworker_core::mcp::{self, ToolResult};
use coworker_core::token::{RunClaims, TokenKey};
use serde_json::{Value, json};
use std::sync::Arc;
use tracing::Instrument;
use tracing_opentelemetry::OpenTelemetrySpanExt;

#[derive(Clone)]
pub struct AppState {
    pub system: Arc<dyn System>,
    pub key: TokenKey,
}

pub fn router(state: AppState) -> Router {
    Router::new().route("/mcp", post(handle)).route("/healthz", get(|| async { "ok" })).with_state(state)
}

async fn handle(State(state): State<AppState>, headers: HeaderMap, Json(req): Json<mcp::Request>) -> Json<Value> {
    let bearer = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or_default();
    let claims = match state.key.verify(bearer) {
        Ok(c) => c,
        Err(e) => return Json(mcp::error(&req.id, mcp::UNAUTHORIZED, &e.to_string())),
    };
    let system = state.system.as_ref();
    Json(match req.method.as_str() {
        "initialize" => mcp::ok(
            &req.id,
            json!({
                "protocolVersion": mcp::PROTOCOL_VERSION,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": format!("foo-{}", system.name()), "version": env!("CARGO_PKG_VERSION") }
            }),
        ),
        "tools/list" => mcp::ok(&req.id, json!({ "tools": system.tools() })),
        "tools/call" => {
            let name = req.params["name"].as_str().unwrap_or_default();
            if !system.tools().iter().any(|t| t.name == name) {
                return Json(mcp::error(&req.id, mcp::INVALID_PARAMS, &format!("unknown tool `{name}`")));
            }
            let args = req.params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let tp = headers.get("traceparent").and_then(|v| v.to_str().ok());
            mcp::ok(&req.id, call_tool(system, &claims, name, args, tp).await.to_mcp())
        }
        other => mcp::error(&req.id, mcp::METHOD_NOT_FOUND, &format!("method `{other}` is not supported")),
    })
}

/// One tool call in its own span, under the gateway's span (P2-06).
async fn call_tool(system: &dyn System, claims: &RunClaims, name: &str, args: Value, traceparent: Option<&str>) -> ToolResult {
    let span = tracing::info_span!("mcp tool call", otel.name = %format!("mcp-{} {name}", system.name()), otel.kind = "server");
    let _ = span.set_parent(coworker_core::telemetry::parent_from(traceparent));
    span.set_attribute("coworker.system", system.name());
    span.set_attribute("coworker.tool", name.to_string());
    let input = json!({ "tool": name, "arguments": args.clone(), "requester": claims.sub });
    let result = system.call(claims, name, args).instrument(span.clone()).await.unwrap_or_else(|refused| refused);
    span.set_attribute("coworker.outcome", result.kind());
    // Arguments and the raw result, before the gateway's post-processing (Langfuse Input/Output).
    coworker_core::telemetry::record_io(&span, &input, &result.to_model_message());
    tracing::info!(system = system.name(), tool = name, requester = ?claims.sub, coworker = %claims.act, outcome = result.kind(), "tool call");
    result
}
