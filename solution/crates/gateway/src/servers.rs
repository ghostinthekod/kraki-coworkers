//! The MCP servers behind the gateway, one per system, and which tool each serves.

use crate::state::AppState;
use coworker_core::mcp::{self, ToolDef, ToolResult};
use serde_json::{Value, json};

pub const SYSTEMS: &[&str] = &["gitea", "redmine", "bookstack", "mattermost"];

/// Which system serves a tool (ADR 0007: tools follow from scope).
pub fn system_of(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "who_owns" | "find_runbook" | "list_repo_files" | "read_repo_file" | "repo_history" | "list_prs" | "read_pr" | "my_recent_work" => "gitea",
        "query_tickets" | "read_ticket" | "propose_ticket" => "redmine",
        "search_docs" | "read_doc" | "list_docs" => "bookstack",
        "read_channel" => "mattermost",
        _ => return None,
    })
}

/// Calls one MCP server's tool with a run token (and the caller's `traceparent`, if any).
pub async fn call(state: &AppState, system: &str, token: &str, tool: &str, args: Value, traceparent: Option<&str>) -> ToolResult {
    let Some(url) = state.servers.get(system) else {
        return ToolResult::rejected(format!("no MCP server for {system}"));
    };
    let mut req = state.http.post(url).bearer_auth(token).json(&mcp::Request::new(1, "tools/call", json!({ "name": tool, "arguments": args })));
    if let Some(tp) = traceparent {
        req = req.header("traceparent", tp);
    }
    match req.send().await {
        Ok(resp) => match resp.json::<Value>().await {
            Ok(v) if v.get("result").is_some() => ToolResult::from_mcp(&v["result"]),
            Ok(v) => ToolResult::rejected(format!("{system} server error: {}", v["error"]["message"].as_str().unwrap_or("unknown"))),
            Err(e) => ToolResult::rejected(format!("{system} server returned no JSON: {e}")),
        },
        Err(e) => ToolResult::rejected(format!("{system} server unreachable: {e}")),
    }
}

/// One server's tools; none if it can't be reached.
pub async fn list(state: &AppState, system: &str, token: &str) -> Vec<ToolDef> {
    let Some(url) = state.servers.get(system) else { return vec![] };
    let Ok(resp) = state.http.post(url).bearer_auth(token).json(&mcp::Request::new(1, "tools/list", json!({}))).send().await else { return vec![] };
    resp.json::<Value>().await.ok().and_then(|v| serde_json::from_value(v["result"]["tools"].clone()).ok()).unwrap_or_default()
}
