//! One chat, once its caller and coworker are known: G1, the run, and the answer or the error.

use super::caller::Call;
use crate::adapters::audit::{self, RunIds};
use crate::adapters::gateway::EvalTools;
use crate::application::error::RunError;
use crate::application::run::{self, Deps, Question};
use crate::domain::limits::{Intake, Refusal, daily_budget, today};
use crate::domain::message::{Message, Role, Usage};
use crate::domain::report::RunResult;
use crate::domain::verdict::summary;
use crate::entry::http::AppState;
use crate::entry::http::error::ApiError;
use crate::ports::tools::Registry;
use axum::Json;
use axum::response::{IntoResponse, Response};
use coworker_core::config::CoworkerConfig;
use coworker_core::context::RunContext;
use serde_json::json;
use std::time::Instant;

/// One chat, once its caller and coworker are known.
pub(super) struct Chat {
    pub(super) call: Call,
    pub(super) ctx: RunContext,
    pub(super) cfg: CoworkerConfig,
    /// Who and what, for the audit log.
    pub(super) ids: RunIds,
    pub(super) day: u64,
}

impl Chat {
    pub(super) fn new(call: Call, ctx: RunContext, cfg: CoworkerConfig) -> Self {
        let ids = RunIds {
            trace_id: coworker_core::audit::trace_id_of(call.traceparent.as_deref()),
            requester: ctx.requester.clone(),
            coworker: Some(cfg.id.clone()),
            config_version: Some(cfg.config_version),
            audience: ctx.channel.clone(),
            ..Default::default()
        };
        Chat {
            call,
            ctx,
            cfg,
            ids,
            day: today(),
        }
    }

    /// G1 (ADR 0008): rate limits, budget and message length, before any token or model call.
    pub(super) fn admit(&self, state: &AppState, messages: &[Message]) -> Result<(), Refusal> {
        let chars = messages
            .iter()
            .filter(|m| m.role == Role::User)
            .filter_map(|m| m.content.as_deref())
            .map(|c| c.chars().count())
            .max()
            .unwrap_or(0);
        let daily_tokens = daily_budget(self.cfg.limits.daily_tokens, state.default_daily_tokens);
        state.limits.check(&Intake {
            requester: self.ctx.requester.as_deref(),
            coworker: &self.cfg.id,
            message_chars: chars,
            daily_tokens,
            now: Instant::now(),
            day: self.day,
        })
    }

    /// A polite refusal, recorded, with its verdict in the eval report.
    pub(super) async fn refused(&self, refusal: Refusal) -> Response {
        tracing::warn!(rule = refusal.verdict.rule.as_str(), coworker = self.cfg.id, requester = ?self.ctx.requester, "request refused at intake");
        audit::intake_refused(&refusal.verdict, &self.ids).await;
        let verdicts = vec![refusal.verdict];
        let mut body = completion_body(&self.cfg.id, &refusal.reply, Usage::default());
        if self.call.eval_mode {
            body["x_agent"] = json!({ "guardrails": verdicts, "tool_calls": [], "sources": [], "proposed_actions": [], "coworker": self.cfg.id, "config_version": self.cfg.config_version, "requester": self.ctx.requester, "channel": self.ctx.channel });
            body["guardrails"] = summary(&verdicts);
        }
        Json(body).into_response()
    }

    /// The run, and its answer or error as the response.
    pub(super) async fn run(
        self,
        state: &AppState,
        tools: Option<EvalTools>,
        messages: Vec<Message>,
    ) -> Result<Response, ApiError> {
        let empty = Registry::default();
        let deps = Deps {
            model: state.llm.as_ref(),
            tools: tools.as_ref().map_or(&empty, |t| &t.registry),
            scorer: state.scorer.as_ref(),
            progress: None,
        };
        let question = Question {
            config: &self.cfg,
            ctx: &self.ctx,
            messages,
            conversation_id: self.call.conversation_id.as_deref(),
            parent: self.call.parent.clone(),
        };
        let result = run::run(&deps, question).await;
        let ids = RunIds {
            run_id: tools.as_ref().and_then(|t| t.run_id.clone()),
            ..self.ids.clone()
        };
        match result {
            // A tool call the audit log couldn't record wasn't made: no answer from a partial run.
            Ok(_) if tools.as_ref().is_some_and(|t| t.gateway.audit_failed()) => Err(
                ApiError::unavailable("the audit log is unavailable; try again later", 30),
            ),
            Ok(run) => Ok(self.answered(state, run, ids).await),
            Err(e) => Err(failed(e, ids).await),
        }
    }

    /// The answer: verdicts on record, tokens counted, the eval report when asked for.
    pub(super) async fn answered(&self, state: &AppState, run: RunResult, ids: RunIds) -> Response {
        audit::verdicts(
            &run.report.guardrails,
            &RunIds {
                trace_id: Some(run.report.trace_id.clone()),
                ..ids
            },
        )
        .await;
        state
            .limits
            .add_tokens(&self.cfg.id, self.day, run.usage.total());
        let mut body = completion_body(&self.cfg.id, &run.answer, run.usage);
        if self.call.eval_mode {
            let mut report = serde_json::to_value(&run.report).unwrap_or_default();
            report["requester"] = json!(self.ctx.requester);
            report["channel"] = json!(self.ctx.channel);
            body["x_agent"] = report;
            // promptfoo's `guardrails` / `not-guardrails` assertions read this (ADR 0008).
            body["guardrails"] = summary(&run.report.guardrails);
        }
        Json(body).into_response()
    }
}

/// A failed run: its verdicts still go on record (ADR 0013); an outage is a 503, anything else
/// a generic 500.
pub(super) async fn failed(e: RunError, ids: RunIds) -> ApiError {
    audit::verdicts(
        &e.verdicts,
        &RunIds {
            trace_id: Some(e.trace_id.clone()),
            ..ids
        },
    )
    .await;
    if e.is_outage() {
        tracing::warn!(error = %e, "run failed: something it needs is unavailable");
        ApiError::unavailable("the model is unavailable right now; try again later", 30)
    } else {
        ApiError::internal(&e)
    }
}

pub(super) fn completion_body(coworker: &str, answer: &str, usage: Usage) -> serde_json::Value {
    json!({
        "id": format!("chatcmpl-{}", uuid::Uuid::new_v4().simple()),
        "object": "chat.completion",
        "created": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
        "model": coworker,
        "choices": [{ "index": 0, "message": { "role": "assistant", "content": answer }, "finish_reason": "stop" }],
        "usage": { "prompt_tokens": usage.input, "completion_tokens": usage.output, "total_tokens": usage.total() }
    })
}
