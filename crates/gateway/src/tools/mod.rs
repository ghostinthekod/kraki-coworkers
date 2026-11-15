//! The MCP gateway `POST /mcp` (ADR 0001, 0006): every tool call the agent makes passes through
//! here. It lists the tools the run token's scope allows and hands each call to [`call`].

mod call;
pub mod policy;

use crate::servers::{self, SYSTEMS, system_of};
use crate::state::AppState;
use crate::tokens::GATEWAY_ACTOR;
use axum::{Json, extract::State, http::HeaderMap};
use coworker_core::mcp::{self, ToolDef};
use coworker_core::token::{RunClaims, TokenError};
use serde_json::{Value, json};

/// Who is calling: a verified run token (never one of the gateway's own), and the trace the call
/// is part of.
pub(crate) struct Caller {
    pub claims: RunClaims,
    pub token: String,
    pub traceparent: Option<String>,
}

/// Why a caller may not use the gateway.
enum Unauthorized {
    /// No valid run token.
    Token(TokenError),
    /// One of the gateway's own tokens, which are for its internal lookups only.
    InternalToken,
}

impl std::fmt::Display for Unauthorized {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unauthorized::Token(e) => write!(f, "{e}"),
            Unauthorized::InternalToken => f.write_str("internal tokens can't call tools through the gateway"),
        }
    }
}

impl Caller {
    fn from_headers(state: &AppState, headers: &HeaderMap) -> Result<Self, Unauthorized> {
        let header = |n: &str| headers.get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
        let token = header("authorization").and_then(|v| v.strip_prefix("Bearer ").map(str::to_string)).unwrap_or_default();
        let claims = state.key.verify(&token).map_err(Unauthorized::Token)?;
        if claims.act == GATEWAY_ACTOR {
            return Err(Unauthorized::InternalToken);
        }
        Ok(Caller { claims, token, traceparent: header("traceparent") })
    }
}

pub async fn handle(State(state): State<AppState>, headers: HeaderMap, Json(req): Json<mcp::Request>) -> Json<Value> {
    let caller = match Caller::from_headers(&state, &headers) {
        Ok(c) => c,
        Err(why) => return Json(mcp::error(&req.id, mcp::UNAUTHORIZED, &why.to_string())),
    };
    Json(match req.method.as_str() {
        "initialize" => mcp::ok(&req.id, server_info()),
        "tools/list" => mcp::ok(&req.id, json!({ "tools": list_tools(&state, &caller).await })),
        "tools/call" => call::run(&state, &caller, &req).await,
        other => mcp::error(&req.id, mcp::METHOD_NOT_FOUND, &format!("method `{other}` is not supported")),
    })
}

fn server_info() -> Value {
    json!({ "protocolVersion": mcp::PROTOCOL_VERSION, "capabilities": { "tools": {} }, "serverInfo": { "name": "foo-gateway", "version": env!("CARGO_PKG_VERSION") } })
}

/// The tools the token's scope allows, from the servers that serve them.
async fn list_tools(state: &AppState, caller: &Caller) -> Vec<ToolDef> {
    let allowed = caller.claims.scope.tools();
    let mut tools = Vec::new();
    for system in SYSTEMS.iter().filter(|s| allowed.iter().any(|t| system_of(t) == Some(**s))) {
        let served = servers::list(state, system, &caller.token).await;
        tools.extend(served.into_iter().filter(|t| allowed.contains(&t.name.as_str())).map(|t| policy::narrow(t, &caller.claims)));
    }
    tools
}
