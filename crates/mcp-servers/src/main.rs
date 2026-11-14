//! MCP servers for Foo's systems (ADR 0001). One binary; `SYSTEM` picks which system this process
//! serves, and each process gets only that system's credentials, so a compromised server exposes
//! one system, not four.
//!
//!   SYSTEM=gitea       GITEA_URL, GITEA_TOKEN          reads as the requester (`Sudo:`)
//!   SYSTEM=redmine     REDMINE_URL, REDMINE_API_KEY    reads as the requester (`X-Redmine-Switch-User:`)
//!   SYSTEM=bookstack   BOOKSTACK_URL, BOOKSTACK_TOKEN_ID/SECRET   team-scoped reader (no impersonation)
//!   SYSTEM=mattermost  MATTERMOST_URL, MATTERMOST_TOKEN  reads after checking the requester's membership
//!
//! Every request carries the run token (`Authorization: Bearer`), verified with RUN_TOKEN_KEY.
//! Every server drops off-limits resources from its results (ADR 0006, layer 5) and returns
//! source records with dates (ADR 0005).

mod bookstack;
mod gitea;
mod http;
mod mattermost;
mod redmine;

use axum::{Json, Router, extract::State, http::HeaderMap, routing::get, routing::post};
use coworker_core::mcp::{self, ToolDef, ToolResult};
use coworker_core::token::{RunClaims, TokenKey};
use serde_json::{Value, json};
use std::sync::Arc;
use tracing::Instrument;
use tracing_opentelemetry::OpenTelemetrySpanExt;

/// One system's tools.
pub trait System: Send + Sync {
    fn name(&self) -> &'static str;
    fn tools(&self) -> Vec<ToolDef>;
    fn call<'a>(
        &'a self,
        claims: &'a RunClaims,
        tool: &'a str,
        args: Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ToolResult> + Send + 'a>>;
}

#[derive(Clone)]
struct AppState {
    system: Arc<dyn System>,
    key: TokenKey,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let service = format!("coworker-mcp-{}", std::env::var("SYSTEM").unwrap_or_default());
    let telemetry = coworker_core::telemetry::init(&service)?;
    let system: Arc<dyn System> = match std::env::var("SYSTEM").unwrap_or_default().as_str() {
        "gitea" => Arc::new(gitea::Gitea::from_env()?),
        "redmine" => Arc::new(redmine::Redmine::from_env()?),
        "bookstack" => Arc::new(bookstack::BookStack::from_env()?),
        "mattermost" => Arc::new(mattermost::Mattermost::from_env()?),
        other => anyhow::bail!("SYSTEM must be gitea, redmine, bookstack or mattermost (got `{other}`)"),
    };
    let state = AppState { system: system.clone(), key: TokenKey::from_env()? };
    let app = router(state);
    let addr = std::env::var("LISTEN_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!(%addr, system = system.name(), "MCP server listening");
    axum::serve(listener, app).await?;
    if let Some(p) = telemetry {
        let _ = p.shutdown();
    }
    Ok(())
}

fn router(state: AppState) -> Router {
    Router::new().route("/mcp", post(handle)).route("/healthz", get(|| async { "ok" })).with_state(state)
}

async fn handle(State(state): State<AppState>, headers: HeaderMap, Json(req): Json<mcp::Request>) -> Json<Value> {
    let bearer = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default();
    let claims = match state.key.verify(bearer) {
        Ok(c) => c,
        Err(e) => return Json(mcp::error(&req.id, mcp::UNAUTHORIZED, &e.to_string())),
    };
    let system = &state.system;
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
            // One span per call, under the gateway's span (P2-06).
            let tp = headers.get("traceparent").and_then(|v| v.to_str().ok());
            let span = tracing::info_span!("mcp tool call", otel.name = %format!("mcp-{} {name}", system.name()), otel.kind = "server");
            let _ = span.set_parent(coworker_core::telemetry::parent_from(tp));
            span.set_attribute("coworker.system", system.name());
            span.set_attribute("coworker.tool", name.to_string());
            let input = json!({ "tool": name, "arguments": args.clone(), "requester": claims.sub });
            let result = system.call(&claims, name, args).instrument(span.clone()).await;
            span.set_attribute("coworker.outcome", result.kind());
            // Arguments and the raw result, before the gateway's post-processing (Langfuse Input/Output).
            coworker_core::telemetry::record_io(&span, &input, &result.to_model_message());
            tracing::info!(system = system.name(), tool = name, requester = ?claims.sub, coworker = %claims.act, outcome = result.kind(), "tool call");
            mcp::ok(&req.id, result.to_mcp())
        }
        other => mcp::error(&req.id, mcp::METHOD_NOT_FOUND, &format!("method `{other}` is not supported")),
    })
}

/// A tool definition with a JSON-schema object of string/integer properties.
pub fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> ToolDef {
    ToolDef {
        name: name.into(),
        description: description.into(),
        input_schema: json!({ "type": "object", "properties": properties, "required": required, "additionalProperties": false }),
    }
}

/// A required string argument, or an invalid-call result.
pub fn arg_str(args: &Value, key: &str) -> Result<String, ToolResult> {
    match args.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => Ok(v.to_string()),
        None => Err(ToolResult::invalid(format!("`{key}` is required and must be a non-empty string"))),
    }
}

pub fn opt_str(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// Whole days between an RFC 3339 / ISO date and now (approximate: days since 1970 by y/m/d).
pub fn age_days(date: &str) -> Option<i64> {
    let d = date.get(..10)?;
    let mut p = d.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, day) = (p.next()??, p.next()??, p.next()??);
    let days = |y: i64, m: i64, d: i64| {
        let (y, m) = if m <= 2 { (y - 1, m + 12) } else { (y, m) };
        365 * y + y / 4 - y / 100 + y / 400 + (153 * (m - 3) + 2) / 5 + d
    };
    let now = coworker_core::token::now() as i64 / 86_400;
    let epoch = days(1970, 1, 1);
    Some(now - (days(y, m, day) - epoch))
}

/// `2026-09-27 01:28 UTC` from milliseconds since 1970 (Mattermost's `create_at`). Models misread
/// raw epoch numbers, so tools hand them dates.
pub fn utc_from_ms(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} UTC", rem / 3600, rem % 3600 / 60)
}

/// Plain text from simple HTML (search previews, page bodies).
pub fn strip_html(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&quot;", "\"").replace("&#039;", "'").replace("&lt;", "<").replace("&gt;", ">").split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_advertised_tool_has_a_progress_label() {
        // Placeholder credentials: building a server makes no request.
        for k in ["BOOKSTACK_TOKEN_ID", "BOOKSTACK_TOKEN_SECRET", "GITEA_TOKEN", "MATTERMOST_TOKEN", "REDMINE_API_KEY"] {
            // SAFETY: tests in this module only read these variables, and set the same values.
            unsafe { std::env::set_var(k, "test") };
        }
        let systems: Vec<Box<dyn System>> = vec![
            Box::new(bookstack::BookStack::from_env().unwrap()),
            Box::new(gitea::Gitea::from_env().unwrap()),
            Box::new(mattermost::Mattermost::from_env().unwrap()),
            Box::new(redmine::Redmine::from_env().unwrap()),
        ];
        let missing: Vec<String> = systems.iter().flat_map(|s| s.tools()).map(|t| t.name).filter(|n| !coworker_core::progress::has_label(n)).collect();
        assert!(missing.is_empty(), "tools with no progress label in coworker_core::progress: {missing:?}");
    }

    #[test]
    fn epoch_milliseconds_become_utc_dates() {
        assert_eq!(utc_from_ms(0), "1970-01-01 00:00 UTC");
        assert_eq!(utc_from_ms(1_790_386_080_000), "2026-09-26 01:28 UTC");
        assert_eq!(utc_from_ms(951_782_400_000), "2000-02-29 00:00 UTC");
    }

    #[test]
    fn age_is_counted_in_days() {
        let days_since_epoch = coworker_core::token::now() as i64 / 86_400;
        assert_eq!(age_days("1970-01-01T00:00:00Z"), Some(days_since_epoch));
        assert_eq!(age_days("1970-03-01"), Some(days_since_epoch - 59));
        assert!(age_days("garbage").is_none());
    }

    #[test]
    fn html_becomes_plain_text() {
        assert_eq!(strip_html("<p>Procurement &amp; <b>security</b> review.</p>"), "Procurement & security review.");
    }
}
