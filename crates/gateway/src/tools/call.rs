//! One `tools/call`: the G3 checks, the audit record before (ADR 0013: a call that can't be
//! recorded isn't made), the call, post-processing, a proposal for a checked draft (phase 5), the
//! span and log line, and the audit record after.

use super::{Caller, policy};
use crate::servers::{self, system_of};
use crate::state::AppState;
use coworker_core::audit::{self, AuditEvent};
use coworker_core::mcp::{self, Outcome, ToolResult};
use serde_json::{Value, json};
use std::time::Instant;
use tracing::Instrument;
use tracing_opentelemetry::OpenTelemetrySpanExt;

pub(super) async fn run(state: &AppState, caller: &Caller, req: &mcp::Request) -> Value {
    let call = ToolCall::new(caller, &req.params);
    let span = call.span();
    let precheck = policy::check_call(&caller.claims, &call.name, &call.args);
    let audit_us = match call.record_before(precheck.as_ref()).await {
        Ok(us) => us,
        Err(e) => {
            tracing::error!(error = %e, tool = %call.name, run_id = %caller.claims.run_id, "tool call not made: the audit log is unavailable");
            return mcp::error(&req.id, mcp::UNAVAILABLE, &e.to_string());
        }
    };
    let result = call.perform(state, precheck).instrument(span.clone()).await;
    call.trace(&span, &result);
    call.log(&result);
    if let Err(e) = call.record_after(&result, audit_us).await {
        tracing::error!(error = %e, tool = %call.name, run_id = %caller.claims.run_id, "tool result withheld: the audit log is unavailable");
        return mcp::error(&req.id, mcp::UNAVAILABLE, &e.to_string());
    }
    mcp::ok(&req.id, result.to_mcp())
}

struct ToolCall<'a> {
    caller: &'a Caller,
    name: String,
    args: Value,
    trace_id: Option<String>,
    started: Instant,
}

impl<'a> ToolCall<'a> {
    fn new(caller: &'a Caller, params: &Value) -> Self {
        ToolCall {
            caller,
            name: params["name"].as_str().unwrap_or_default().to_string(),
            args: policy::tidy_args(params.get("arguments").cloned().unwrap_or_else(|| json!({}))),
            trace_id: audit::trace_id_of(caller.traceparent.as_deref()),
            started: Instant::now(),
        }
    }

    /// One span per call, under the agent's execute_tool span (P2-06).
    fn span(&self) -> tracing::Span {
        let span = tracing::info_span!("gateway tool call", otel.name = %format!("gateway {}", self.name), otel.kind = "server");
        let _ = span.set_parent(coworker_core::telemetry::parent_from(self.caller.traceparent.as_deref()));
        span.set_attribute("coworker.tool", self.name.clone());
        span.set_attribute("coworker.id", self.caller.claims.act.clone());
        span.set_attribute("coworker.run_id", self.caller.claims.run_id.clone());
        span
    }

    fn audit_event(&self, event: &str) -> AuditEvent {
        let claims = &self.caller.claims;
        let mut ev = AuditEvent::new("gateway", event);
        ev.run_id = Some(claims.run_id.clone());
        ev.trace_id = self.trace_id.clone();
        ev.requester = claims.sub.clone();
        ev.coworker = Some(claims.act.clone());
        ev.config_version = Some(claims.config_version as i32);
        ev.audience = Some(claims.audience.channel.clone().unwrap_or_else(|| claims.audience.kind.clone()));
        ev.tool_or_rule = Some(self.name.clone());
        ev.resource_system = system_of(&self.name).map(str::to_string);
        ev.resource_id = audit::resource_of(&self.args);
        ev
    }

    /// The record of the call before it is made; how long publishing it took (µs).
    async fn record_before(&self, precheck: Option<&ToolResult>) -> Result<u64, audit::AuditUnavailable> {
        let mut ev = self.audit_event("tool_call");
        ev.outcome = Some(if precheck.is_some() { "refused" } else { "allowed" }.into());
        ev.reason = precheck.and_then(reason).map(str::to_string);
        ev.detail = audit::tool_detail(&self.args);
        let started = Instant::now();
        audit::publish(ev).await?;
        Ok(started.elapsed().as_micros() as u64)
    }

    /// The call itself, unless G3 refused it, then post-processing. A checked draft becomes a
    /// stored proposal, waiting for the requester (phase 5).
    async fn perform(&self, state: &AppState, precheck: Option<ToolResult>) -> ToolResult {
        let claims = &self.caller.claims;
        let result = match (precheck, system_of(&self.name)) {
            (Some(refused), _) => return refused,
            (None, None) => return ToolResult::invalid(format!("unknown tool `{}`", self.name)),
            (None, Some(system)) => {
                tracing::Span::current().set_attribute("coworker.system", system);
                let next = coworker_core::telemetry::current_traceparent().or_else(|| self.caller.traceparent.clone());
                policy::post_process(claims, servers::call(state, system, &self.caller.token, &self.name, self.args.clone(), next.as_deref()).await)
            }
        };
        match (&result.outcome, self.name.as_str()) {
            (Outcome::Ok(draft), "propose_ticket") => crate::approvals::propose(state, claims, self.trace_id.clone(), draft).await,
            _ => result,
        }
    }

    /// What the gateway passed on and what it returned after post-processing (Langfuse
    /// Input/Output).
    fn trace(&self, span: &tracing::Span, result: &ToolResult) {
        span.set_attribute("coworker.outcome", result.kind());
        coworker_core::telemetry::record_io(span, &json!({ "tool": self.name, "arguments": self.args }), &result.to_model_message());
        if let Outcome::Rejected(why) = &result.outcome {
            span.set_attribute("coworker.rejected", why.clone());
        }
    }

    /// Audit log line (ADR 0001): one per call; arguments only, never content.
    fn log(&self, result: &ToolResult) {
        let claims = &self.caller.claims;
        tracing::info!(
            event = "tool_call",
            run_id = %claims.run_id,
            coworker = %claims.act,
            requester = ?claims.sub,
            audience = ?claims.audience.channel,
            tool = %self.name,
            arguments = %audit::tool_detail(&self.args),
            outcome = result.kind(),
            reason = reason(result).unwrap_or_default(),
            sources = result.sources.len(),
            ms = self.started.elapsed().as_millis() as u64,
        );
    }

    /// What came back: the outcome and the ids of the sources, never the content. Not recorded,
    /// not returned.
    async fn record_after(&self, result: &ToolResult, audit_us: u64) -> Result<(), audit::AuditUnavailable> {
        let mut ev = self.audit_event("tool_result");
        ev.outcome = Some(result.kind().into());
        ev.reason = reason(result).map(str::to_string);
        ev.detail = json!({ "sources": result.sources.iter().map(|s| s.id.clone()).collect::<Vec<_>>(), "ms": self.started.elapsed().as_millis() as u64, "audit_publish_us": audit_us });
        audit::publish(ev).await
    }
}

/// Why a call was refused or invalid.
fn reason(result: &ToolResult) -> Option<&str> {
    match &result.outcome {
        Outcome::Rejected(r) | Outcome::InvalidCall(r) => Some(r),
        Outcome::Ok(_) => None,
    }
}
