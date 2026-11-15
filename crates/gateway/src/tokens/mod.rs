//! Run token service (ADR 0001). Two ways in, one token out:
//!
//! * **Production** (phase 3, P3-02; [`post`]): an agent worker sends only a post id, the
//!   coworker and its job id, with its worker login. The service reads the post from Mattermost
//!   itself and takes the author and channel from Mattermost's record, so a worker can never name
//!   a person.
//! * **Eval** (ADR 0005; [`eval`]): the signed eval context, only where `EVAL_CONTEXT_KEY` is set.
//!
//! Both then look up the requester's email (identity map), the audience (channel type) and the
//! coworker's scope, and sign a 15-minute run token.

mod eval;
mod post;

use crate::servers;
use crate::state::AppState;
use axum::{Json, body::Bytes, extract::State, http::HeaderMap, http::StatusCode};
use coworker_core::audit::{self, AuditEvent};
use coworker_core::config::CoworkerConfig;
use coworker_core::mcp::Outcome;
use coworker_core::token::{Audience, RunClaims, now};
use serde_json::{Value, json};
use tracing::Instrument;
use tracing_opentelemetry::OpenTelemetrySpanExt;

/// Run tokens live 15 minutes (ADR 0001).
pub const TOKEN_TTL_SECS: u64 = 15 * 60;
/// The actor of the gateway's own tokens, used only for internal lookups (whois, channel_info, get_post).
pub const GATEWAY_ACTOR: &str = "gateway";

/// A response: the signed token, or why there is none.
type Answer = (StatusCode, Json<Value>);

fn err(status: StatusCode, message: &str) -> Answer {
    tracing::warn!(event = "token_refused", status = status.as_u16(), reason = message);
    (status, Json(json!({ "error": message })))
}

/// `POST /tokens`. A worker login (`Authorization: Bearer`) and a JSON body take the production
/// path; otherwise the eval context headers.
pub async fn issue(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Answer {
    let bearer = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).map(str::to_string);
    let tp = headers.get("traceparent").and_then(|v| v.to_str().ok());
    let path = if bearer.is_some() { "post" } else { "eval" };
    let span = token_span(path, tp);
    let mut facts = Facts::default();
    let answer = answer(&state, bearer.as_deref(), &headers, &body, &mut facts).instrument(span.clone()).await;
    let answer = record(answer, &facts, path, tp).await;
    trace(&span, path, &headers, &body, &answer);
    answer
}

/// One span per request, under the caller's trace (worker job or eval run), so the token and
/// its Mattermost lookups show up in the run's trace instead of as stray traces.
fn token_span(path: &str, traceparent: Option<&str>) -> tracing::Span {
    let span = tracing::info_span!("run token service", otel.name = %format!("tokens {path}"), otel.kind = "server");
    let _ = span.set_parent(coworker_core::telemetry::parent_from(traceparent));
    span.set_attribute("coworker.token.path", path.to_string());
    span
}

async fn answer(state: &AppState, bearer: Option<&str>, headers: &HeaderMap, body: &[u8], facts: &mut Facts) -> Answer {
    let result = match bearer {
        Some(b) => post::from_post(state, b, body, facts).await,
        None => eval::from_eval_context(state, headers, facts).await,
    };
    result.unwrap_or_else(|refused| refused)
}

/// The audit record (ADR 0013). A token that can't be recorded isn't given out.
async fn record(answer: Answer, facts: &Facts, path: &str, traceparent: Option<&str>) -> Answer {
    let issued = answer.0 == StatusCode::OK;
    let mut ev = facts.event(issued);
    ev.run_id = answer.1["run_id"].as_str().map(str::to_string);
    ev.trace_id = audit::trace_id_of(traceparent);
    ev.reason = answer.1["error"].as_str().map(str::to_string);
    ev.detail = json!({ "path": path, "status": answer.0.as_u16() });
    match audit::publish(ev).await {
        Err(e) if issued => {
            tracing::error!(error = %e, "token not recorded in the audit log; refusing it");
            (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "error": e.to_string() })))
        }
        Err(e) => {
            tracing::warn!(error = %e, "refusal not recorded in the audit log");
            answer
        }
        Ok(()) => answer,
    }
}

/// Input and output for Langfuse: what was asked, and the answer without the signed token.
fn trace(span: &tracing::Span, path: &str, headers: &HeaderMap, body: &[u8], answer: &Answer) {
    span.set_attribute("http.response.status_code", answer.0.as_u16() as i64);
    let input = if path == "post" {
        serde_json::from_slice::<Value>(body).unwrap_or(Value::Null)
    } else {
        json!({ "eval_context": headers.get(coworker_core::eval::CONTEXT_HEADER).and_then(|v| v.to_str().ok()) })
    };
    let mut output = answer.1.0.clone();
    if let Some(o) = output.as_object_mut().filter(|o| o.contains_key("token")) {
        o.insert("token".into(), json!("(signed run token, not recorded)"));
    }
    coworker_core::telemetry::record_io(span, &input, &json!({ "status": answer.0.as_u16(), "body": output }));
}

/// What the audit event says about a token request, filled in as each fact is checked.
#[derive(Default)]
struct Facts {
    post_id: Option<String>,
    job_id: Option<String>,
    coworker: Option<String>,
    requester: Option<String>,
    config_version: Option<u32>,
    audience: Option<String>,
}

impl Facts {
    fn event(&self, issued: bool) -> AuditEvent {
        let mut ev = AuditEvent::new("token-service", if issued { "token_issued" } else { "token_refused" });
        ev.post_id = self.post_id.clone();
        ev.job_id = self.job_id.clone();
        ev.requester = self.requester.clone();
        ev.coworker = self.coworker.clone();
        ev.config_version = self.config_version.map(|v| v as i32);
        ev.audience = self.audience.clone();
        ev.outcome = Some(if issued { "issued" } else { "refused" }.into());
        ev
    }
}

/// A coworker's config: the given version, or the current one.
async fn config_for(state: &AppState, id: &str, version: Option<u32>) -> Result<CoworkerConfig, Answer> {
    match state.configs.get(id, version).await {
        Ok(Some(c)) => Ok(c),
        Ok(None) => Err(err(StatusCode::BAD_REQUEST, &match version {
            Some(v) => format!("coworker `{id}` has no version {v}"),
            None => format!("unknown coworker `{id}`"),
        })),
        Err(e) => Err(err(StatusCode::SERVICE_UNAVAILABLE, &format!("config store: {e}"))),
    }
}

/// One of the gateway's internal lookups on the Mattermost server, in this request's trace.
async fn ask_mattermost(state: &AppState, tool: &str, args: Value) -> Outcome {
    let internal = state.key.sign(&gateway_claims());
    let here = coworker_core::telemetry::current_traceparent();
    servers::call(state, "mattermost", &internal, tool, args, here.as_deref()).await.outcome
}

/// Identity map and audience, then the claims (shared by both paths).
async fn claims_for(state: &AppState, cfg: &CoworkerConfig, requester: Option<String>, channel: Option<String>) -> Result<RunClaims, Answer> {
    let email = match &requester {
        Some(username) => Some(email_of(state, username).await?),
        None => None,
    };
    let audience = match channel.as_deref() {
        None => Audience { kind: if requester.is_some() { "dm" } else { "none" }.into(), channel: None, channel_type: Some("D".into()) },
        Some(ch) => channel_audience(state, ch).await?,
    };
    let iat = now();
    Ok(RunClaims {
        sub: requester,
        email: email.flatten(),
        act: cfg.id.clone(),
        config_version: cfg.config_version,
        scope: cfg.scope.clone(),
        audience,
        home_channel: cfg.home_channel.clone(),
        freshness_threshold_days: cfg.freshness_threshold_days,
        run_id: uuid::Uuid::new_v4().simple().to_string(),
        iat,
        exp: iat + TOKEN_TTL_SECS,
    })
}

/// Identity map: the requester's email links their accounts in the other systems.
async fn email_of(state: &AppState, username: &str) -> Result<Option<String>, Answer> {
    match ask_mattermost(state, "whois", json!({ "username": username })).await {
        Outcome::Ok(v) => Ok(v["email"].as_str().map(str::to_string)),
        _ => Err(err(StatusCode::FORBIDDEN, &format!("unknown requester `{username}`"))),
    }
}

/// Audience: who will see a reply in the channel.
async fn channel_audience(state: &AppState, channel: &str) -> Result<Audience, Answer> {
    match ask_mattermost(state, "channel_info", json!({ "channel": channel })).await {
        Outcome::Ok(v) => Ok(Audience { kind: "channel".into(), channel: Some(channel.to_string()), channel_type: v["type"].as_str().map(str::to_string) }),
        _ => Err(err(StatusCode::BAD_REQUEST, &format!("unknown channel `{channel}`"))),
    }
}

fn signed(state: &AppState, claims: &RunClaims, extra: Value) -> Answer {
    tracing::info!(event = "token_issued", run_id = %claims.run_id, coworker = %claims.act, requester = ?claims.sub, audience = ?claims.audience.channel);
    let mut body = json!({ "token": state.key.sign(claims), "run_id": claims.run_id, "expires_in": TOKEN_TTL_SECS, "config_version": claims.config_version });
    if let (Value::Object(b), Value::Object(e)) = (&mut body, extra) {
        b.extend(e);
    }
    (StatusCode::OK, Json(body))
}

/// A short token for the gateway's own internal lookups.
pub fn gateway_claims() -> RunClaims {
    let iat = now();
    RunClaims {
        sub: None,
        email: None,
        act: GATEWAY_ACTOR.into(),
        config_version: 0,
        scope: Default::default(),
        audience: Audience { kind: "none".into(), channel: None, channel_type: None },
        home_channel: String::new(),
        freshness_threshold_days: 365,
        run_id: "gateway".into(),
        iat,
        exp: iat + 60,
    }
}
