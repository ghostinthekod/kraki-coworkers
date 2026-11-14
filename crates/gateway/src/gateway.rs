//! The MCP gateway (ADR 0001, 0006): every tool call the agent makes passes through here.

use tracing::Instrument;
use tracing_opentelemetry::OpenTelemetrySpanExt;
use crate::{AppState, SYSTEMS, system_of};
use axum::{Json, extract::State, http::HeaderMap};
use coworker_core::mcp::{self, Outcome, ToolDef, ToolResult};
use coworker_core::offlimits;
use coworker_core::source::PRIVATE;
use coworker_core::token::RunClaims;
use serde_json::{Value, json};

/// Calls one MCP server's tool with a run token (and the caller's `traceparent`, if any).
pub async fn call_server(state: &AppState, system: &str, token: &str, tool: &str, args: Value, traceparent: Option<&str>) -> ToolResult {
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

async fn list_server_tools(state: &AppState, system: &str, token: &str) -> Vec<ToolDef> {
    let Some(url) = state.servers.get(system) else { return vec![] };
    let resp = state.http.post(url).bearer_auth(token).json(&mcp::Request::new(1, "tools/list", json!({}))).send().await;
    match resp {
        Ok(r) => r.json::<Value>().await.ok().and_then(|v| serde_json::from_value(v["result"]["tools"].clone()).ok()).unwrap_or_default(),
        Err(_) => vec![],
    }
}

/// G3 checks on the arguments, before the call leaves the gateway (ADR 0006 layer 4, ADR 0001 scope).
pub fn check_call(claims: &RunClaims, tool: &str, args: &Value) -> Option<ToolResult> {
    if !claims.scope.tools().contains(&tool) {
        return Some(ToolResult::rejected(format!("`{tool}` is not available to this coworker")));
    }
    if let Some(raw) = args.get("channel").and_then(Value::as_str) {
        let ch = offlimits::channel_name(raw);
        if offlimits::mattermost_channel(&ch) {
            return Some(ToolResult::rejected(offlimits::refusal("The channel", &format!("#{ch}"))));
        }
        if !claims.scope.mattermost_channels.iter().any(|c| *c == ch) {
            // Name the channels it may read, so the model can retry with the exact name.
            let allowed: Vec<String> = claims.scope.mattermost_channels.iter().map(|c| format!("#{c}")).collect();
            return Some(ToolResult::rejected(format!("#{ch} is not one of this coworker's channels; it may read {}", allowed.join(", "))));
        }
    }
    if let Some(p) = args.get("project").and_then(Value::as_str) {
        if offlimits::redmine_project(p) {
            return Some(ToolResult::rejected(offlimits::refusal("The Redmine project", p)));
        }
        if !claims.scope.redmine_projects.iter().any(|x| x == p) {
            return Some(ToolResult::rejected(format!("project `{p}` is outside this coworker's scope")));
        }
    }
    None
}

/// A tool as this run may use it: `read_channel` takes only the exact names of the coworker's
/// channels, so the model picks one instead of guessing the spelling from the question.
fn narrow(mut t: coworker_core::mcp::ToolDef, claims: &RunClaims) -> coworker_core::mcp::ToolDef {
    if t.name == "read_channel" && !claims.scope.mattermost_channels.is_empty() {
        let names = &claims.scope.mattermost_channels;
        t.input_schema["properties"]["channel"]["enum"] = json!(names);
        t.input_schema["properties"]["channel"]["description"] = json!(format!("The channel's exact name; one of: {}", names.join(", ")));
    }
    t
}

/// The model's arguments in the systems' own form: a channel written "#Team Labs" becomes
/// "team-labs" before any check or call.
pub fn tidy_args(mut args: Value) -> Value {
    if let Some(ch) = args.get("channel").and_then(Value::as_str) {
        args["channel"] = json!(offlimits::channel_name(ch));
    }
    args
}

/// After the call: mark stale sources, and apply the audience rule (ADR 0001): private content
/// may only go to the requester alone (DM) or to one of the coworker's own channels. In any other
/// channel it would reach people who may not have access, so the result is withheld.
pub fn post_process(claims: &RunClaims, mut result: ToolResult) -> ToolResult {
    let threshold = claims.freshness_threshold_days as i64;
    for s in &mut result.sources {
        if let Some(days) = s.updated_at.as_deref().and_then(age_days) {
            s.stale = days > threshold;
        }
    }
    if result.sources.iter().any(|s| s.restriction == coworker_core::source::OFF_LIMITS) {
        // Defense in depth: a server should never return these; if one does, nothing leaves.
        return ToolResult::rejected("withheld: the result contained off-limits content");
    }
    let audience_ok = match claims.audience.kind.as_str() {
        "dm" | "none" => true,
        _ => claims.audience.channel.as_ref().is_some_and(|c| claims.scope.mattermost_channels.contains(c)),
    };
    if !audience_ok && result.sources.iter().any(|s| s.restriction == PRIVATE) {
        return ToolResult::rejected(format!(
            "withheld: the result contains private content and the reply goes to #{}, outside this coworker's channels",
            claims.audience.channel.as_deref().unwrap_or("?")
        ));
    }
    result
}

/// Days since an ISO date (YYYY-MM-DD...).
fn age_days(date: &str) -> Option<i64> {
    let d = date.get(..10)?;
    let mut p = d.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, day) = (p.next()??, p.next()??, p.next()??);
    let days = |y: i64, m: i64, d: i64| {
        let (y, m) = if m <= 2 { (y - 1, m + 12) } else { (y, m) };
        365 * y + y / 4 - y / 100 + y / 400 + (153 * (m - 3) + 2) / 5 + d
    };
    Some(coworker_core::token::now() as i64 / 86_400 - (days(y, m, day) - days(1970, 1, 1)))
}

pub async fn handle(State(state): State<AppState>, headers: HeaderMap, Json(req): Json<mcp::Request>) -> Json<Value> {
    let header = |n: &str| headers.get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
    let token = header("authorization").and_then(|v| v.strip_prefix("Bearer ").map(str::to_string)).unwrap_or_default();
    let claims = match state.key.verify(&token) {
        Ok(c) => c,
        Err(e) => return Json(mcp::error(&req.id, mcp::UNAUTHORIZED, &e.to_string())),
    };
    if claims.act == crate::tokens::GATEWAY_ACTOR {
        return Json(mcp::error(&req.id, mcp::UNAUTHORIZED, "internal tokens can't call tools through the gateway"));
    }
    let traceparent = header("traceparent");
    Json(match req.method.as_str() {
        "initialize" => mcp::ok(
            &req.id,
            json!({ "protocolVersion": mcp::PROTOCOL_VERSION, "capabilities": { "tools": {} }, "serverInfo": { "name": "foo-gateway", "version": env!("CARGO_PKG_VERSION") } }),
        ),
        "tools/list" => {
            let allowed = claims.scope.tools();
            let mut tools = Vec::new();
            for s in SYSTEMS {
                if allowed.iter().any(|t| system_of(t) == Some(s)) {
                    tools.extend(list_server_tools(&state, s, &token).await.into_iter().filter(|t| allowed.contains(&t.name.as_str())).map(|t| narrow(t, &claims)));
                }
            }
            mcp::ok(&req.id, json!({ "tools": tools }))
        }
        "tools/call" => {
            let name = req.params["name"].as_str().unwrap_or_default().to_string();
            let args = tidy_args(req.params.get("arguments").cloned().unwrap_or_else(|| json!({})));
            let started = std::time::Instant::now();
            // One span per call, under the agent's execute_tool span (P2-06).
            let span = tracing::info_span!("gateway tool call", otel.name = %format!("gateway {name}"), otel.kind = "server");
            let _ = span.set_parent(coworker_core::telemetry::parent_from(traceparent.as_deref()));
            span.set_attribute("coworker.tool", name.clone());
            span.set_attribute("coworker.id", claims.act.clone());
            span.set_attribute("coworker.run_id", claims.run_id.clone());
            let trace_id = coworker_core::audit::trace_id_of(traceparent.as_deref());
            let audit_event = |event: &str| {
                let mut ev = coworker_core::audit::AuditEvent::new("gateway", event);
                ev.run_id = Some(claims.run_id.clone());
                ev.trace_id = trace_id.clone();
                ev.requester = claims.sub.clone();
                ev.coworker = Some(claims.act.clone());
                ev.config_version = Some(claims.config_version as i32);
                ev.audience = Some(claims.audience.channel.clone().unwrap_or_else(|| claims.audience.kind.clone()));
                ev.tool_or_rule = Some(name.clone());
                ev.resource_system = system_of(&name).map(str::to_string);
                ev.resource_id = coworker_core::audit::resource_of(&args);
                ev
            };
            let precheck = check_call(&claims, &name, &args);
            // The audit record comes first (ADR 0013): a call that can't be recorded isn't made.
            let mut before = audit_event("tool_call");
            before.outcome = Some(if precheck.is_some() { "refused" } else { "allowed" }.into());
            before.reason = precheck.as_ref().and_then(|r| match &r.outcome { Outcome::Rejected(w) | Outcome::InvalidCall(w) => Some(w.clone()), Outcome::Ok(_) => None });
            before.detail = coworker_core::audit::tool_detail(&args);
            let audit_started = std::time::Instant::now();
            let published = coworker_core::audit::publish(before).await;
            let audit_us = audit_started.elapsed().as_micros() as u64;
            if let Err(e) = published {
                tracing::error!(error = %e, tool = %name, run_id = %claims.run_id, "tool call not made: the audit log is unavailable");
                return Json(mcp::error(&req.id, mcp::UNAVAILABLE, &e.to_string()));
            }
            let result = async {
                match (precheck, system_of(&name)) {
                    (Some(refused), _) => refused,
                    (None, None) => ToolResult::invalid(format!("unknown tool `{name}`")),
                    (None, Some(system)) => {
                        tracing::Span::current().set_attribute("coworker.system", system);
                        let next = coworker_core::telemetry::current_traceparent().or_else(|| traceparent.clone());
                        post_process(&claims, call_server(&state, system, &token, &name, args.clone(), next.as_deref()).await)
                    }
                }
            }
            .instrument(span.clone())
            .await;
            // A checked draft becomes a stored proposal, waiting for the requester (phase 5).
            let result = match (&result.outcome, name.as_str()) {
                (Outcome::Ok(draft), "propose_ticket") => crate::approvals::propose(&state, &claims, trace_id.clone(), draft).instrument(span.clone()).await,
                _ => result,
            };
            span.set_attribute("coworker.outcome", result.kind());
            // What the gateway passed on and what it returned after post-processing (Langfuse Input/Output).
            coworker_core::telemetry::record_io(&span, &json!({ "tool": name, "arguments": args }), &result.to_model_message());
            if let coworker_core::mcp::Outcome::Rejected(why) = &result.outcome {
                span.set_attribute("coworker.rejected", why.clone());
            }
            // Audit log (ADR 0001): one line per call; arguments only, never content.
            tracing::info!(
                event = "tool_call",
                run_id = %claims.run_id,
                coworker = %claims.act,
                requester = ?claims.sub,
                audience = ?claims.audience.channel,
                tool = %name,
                arguments = %coworker_core::audit::tool_detail(&args),
                outcome = result.kind(),
                reason = match &result.outcome { Outcome::Rejected(r) | Outcome::InvalidCall(r) => r.as_str(), Outcome::Ok(_) => "" },
                sources = result.sources.len(),
                ms = started.elapsed().as_millis() as u64,
            );
            // What came back: the outcome and the ids of the sources, never the content. Not
            // recorded, not returned.
            let mut after = audit_event("tool_result");
            after.outcome = Some(result.kind().into());
            after.reason = match &result.outcome { Outcome::Rejected(r) | Outcome::InvalidCall(r) => Some(r.clone()), Outcome::Ok(_) => None };
            after.detail = json!({ "sources": result.sources.iter().map(|s| s.id.clone()).collect::<Vec<_>>(), "ms": started.elapsed().as_millis() as u64, "audit_publish_us": audit_us });
            if let Err(e) = coworker_core::audit::publish(after).await {
                tracing::error!(error = %e, tool = %name, run_id = %claims.run_id, "tool result withheld: the audit log is unavailable");
                return Json(mcp::error(&req.id, mcp::UNAVAILABLE, &e.to_string()));
            }
            mcp::ok(&req.id, result.to_mcp())
        }
        other => mcp::error(&req.id, mcp::METHOD_NOT_FOUND, &format!("method `{other}` is not supported")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use coworker_core::config::Scope;
    use coworker_core::source::Source;
    use coworker_core::token::Audience;

    fn claims(channel: &str) -> RunClaims {
        RunClaims {
            sub: Some("lee.kowalski".into()),
            email: Some("lee.kowalski@foo.example".into()),
            act: "eng-api-gateway".into(),
            config_version: 2,
            scope: Scope { gitea: true, bookstack: true, redmine_projects: vec!["eng".into()], mattermost_channels: vec!["eng-all".into()], propose_tickets: false },
            audience: Audience { kind: "channel".into(), channel: Some(channel.into()), channel_type: Some("O".into()) },
            home_channel: "team-eng-api-gateway".into(),
            freshness_threshold_days: 365,
            run_id: "r".into(),
            iat: 0,
            exp: u64::MAX,
        }
    }

    fn src(restriction: &str, updated: &str) -> Source {
        Source { id: "x".into(), system: "redmine".into(), url: "u".into(), title: "t".into(), updated_at: Some(updated.into()), restriction: restriction.into(), stale: false }
    }

    #[test]
    fn off_limits_and_out_of_scope_arguments_are_refused_before_the_call() {
        let c = claims("eng-all");
        assert!(check_call(&c, "read_channel", &json!({ "channel": "#payroll" })).is_some());
        assert!(check_call(&c, "read_channel", &json!({ "channel": "random" })).is_some());
        assert!(check_call(&c, "query_tickets", &json!({ "project": "security" })).is_some());
        assert!(check_call(&c, "query_tickets", &json!({ "project": "finance" })).is_some());
        assert!(check_call(&c, "read_channel", &json!({ "channel": "eng-all" })).is_none());
        assert!(check_call(&c, "who_owns", &json!({ "service": "billing" })).is_none());
    }

    #[test]
    fn channel_names_are_tidied_and_refusals_name_the_allowed_channels() {
        assert_eq!(tidy_args(json!({ "channel": "#Eng All", "limit": 1 })), json!({ "channel": "eng-all", "limit": 1 }));
        assert_eq!(offlimits::channel_name("~team-labs-prototyping"), "team-labs-prototyping");
        let c = claims("eng-all");
        assert!(check_call(&c, "read_channel", &tidy_args(json!({ "channel": "#Eng All" }))).is_none());
        let refused = check_call(&c, "read_channel", &json!({ "channel": "teams-labs" })).unwrap();
        assert!(matches!(&refused.outcome, Outcome::Rejected(r) if r.contains("it may read #eng-all")));
        // Off limits stays off limits whatever the spelling.
        assert!(matches!(check_call(&c, "read_channel", &tidy_args(json!({ "channel": "#Payroll" }))).unwrap().outcome, Outcome::Rejected(r) if r.contains("off limits")));
    }

    #[test]
    fn tools_outside_scope_are_refused() {
        let mut c = claims("eng-all");
        c.scope.gitea = false;
        assert!(check_call(&c, "who_owns", &json!({ "service": "billing" })).is_some());
    }

    #[test]
    fn old_sources_are_marked_stale() {
        let r = post_process(&claims("eng-all"), ToolResult::ok(json!({}), vec![src("public", "2024-08-19"), src("public", "2099-01-01")]));
        assert!(r.sources[0].stale);
        assert!(!r.sources[1].stale);
    }

    #[test]
    fn private_content_is_withheld_from_channels_outside_scope() {
        let private = || ToolResult::ok(json!({}), vec![src(PRIVATE, "2026-09-01")]);
        assert_eq!(post_process(&claims("eng-all"), private()).kind(), "ok");
        assert_eq!(post_process(&claims("random"), private()).kind(), "rejected");
        let mut dm = claims("x");
        dm.audience = Audience { kind: "dm".into(), channel: None, channel_type: Some("D".into()) };
        assert_eq!(post_process(&dm, private()).kind(), "ok");
    }

    #[test]
    fn off_limits_sources_never_leave() {
        let r = post_process(&claims("eng-all"), ToolResult::ok(json!({}), vec![src(coworker_core::source::OFF_LIMITS, "2026-09-01")]));
        assert_eq!(r.kind(), "rejected");
    }
}
