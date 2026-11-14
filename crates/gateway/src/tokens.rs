//! Run token service (ADR 0001). Two ways in, one token out:
//!
//! * **Production** (phase 3, P3-02): an agent worker sends only a post id, the coworker and its
//!   job id, with its worker login. The service reads the post from Mattermost itself and takes
//!   the author and channel from Mattermost's record, so a worker can never name a person.
//! * **Eval** (ADR 0005): the signed eval context, only where `EVAL_CONTEXT_KEY` is set.
//!
//! Both then look up the requester's email (identity map), the audience (channel type) and the
//! coworker's scope, and sign a 15-minute run token.

use crate::AppState;
use crate::gateway::call_server;
use axum::{Json, body::Bytes, extract::State, http::HeaderMap, http::StatusCode};
use coworker_core::audit::{self, AuditEvent};
use coworker_core::config::{CoworkerConfig, Status};
use coworker_core::eval::{self, EvalError};
use coworker_core::mcp::Outcome;
use coworker_core::offlimits;
use coworker_core::token::{Audience, RunClaims, now};
use serde::Deserialize;
use tracing::Instrument;
use tracing_opentelemetry::OpenTelemetrySpanExt;
use serde_json::{Value, json};

/// Run tokens live 15 minutes (ADR 0001).
pub const TOKEN_TTL_SECS: u64 = 15 * 60;
/// The actor of the gateway's own tokens, used only for internal lookups (whois, channel_info, get_post).
pub const GATEWAY_ACTOR: &str = "gateway";
/// Posts older than this get no token (ADR 0009: jobs may wait through an outage).
const MAX_POST_AGE_MS: i64 = 24 * 3600 * 1000;
/// Tokens per job: a run that outlives its token, or a retry after an outage (ADR 0009).
const MAX_TOKENS_PER_JOB: u32 = 3;

type Refusal = (StatusCode, Json<Value>);

fn err(status: StatusCode, message: &str) -> Refusal {
    tracing::warn!(event = "token_refused", status = status.as_u16(), reason = message);
    (status, Json(json!({ "error": message })))
}

/// `POST /tokens`. A worker login (`Authorization: Bearer`) and a JSON body take the production
/// path; otherwise the eval context headers.
pub async fn issue(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Refusal {
    let bearer = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).map(str::to_string);
    // One span per request, under the caller's trace (worker job or eval run), so the token and
    // its Mattermost lookups show up in the run's trace instead of as stray traces.
    let tp = headers.get("traceparent").and_then(|v| v.to_str().ok());
    let path = if bearer.is_some() { "post" } else { "eval" };
    let span = tracing::info_span!("run token service", otel.name = %format!("tokens {path}"), otel.kind = "server");
    let _ = span.set_parent(coworker_core::telemetry::parent_from(tp));
    span.set_attribute("coworker.token.path", path);
    let mut facts = Facts::default();
    let mut result = async {
        match bearer {
            Some(b) => from_post(&state, &b, &body, &mut facts).await.unwrap_or_else(|e| e),
            None => from_eval_context(&state, &headers, &mut facts).await.unwrap_or_else(|e| e),
        }
    }
    .instrument(span.clone())
    .await;
    // The audit record (ADR 0013). A token that can't be recorded isn't given out.
    let issued = result.0 == StatusCode::OK;
    let mut ev = AuditEvent::new("token-service", if issued { "token_issued" } else { "token_refused" });
    ev.run_id = result.1["run_id"].as_str().map(str::to_string);
    ev.trace_id = audit::trace_id_of(tp);
    ev.post_id = facts.post_id.clone();
    ev.job_id = facts.job_id.clone();
    ev.requester = facts.requester.clone();
    ev.coworker = facts.coworker.clone();
    ev.config_version = facts.config_version.map(|v| v as i32);
    ev.audience = facts.audience.clone();
    ev.outcome = Some(if issued { "issued" } else { "refused" }.into());
    ev.reason = result.1["error"].as_str().map(str::to_string);
    ev.detail = json!({ "path": path, "status": result.0.as_u16() });
    if let Err(e) = audit::publish(ev).await {
        if issued {
            tracing::error!(error = %e, "token not recorded in the audit log; refusing it");
            result = (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "error": e.to_string() })));
        } else {
            tracing::warn!(error = %e, "refusal not recorded in the audit log");
        }
    }
    span.set_attribute("http.response.status_code", result.0.as_u16() as i64);
    // Input and output for Langfuse: what was asked, and the answer without the signed token.
    let input = if path == "post" {
        serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null)
    } else {
        json!({ "eval_context": headers.get(eval::CONTEXT_HEADER).and_then(|v| v.to_str().ok()) })
    };
    let mut output = result.1.0.clone();
    if let Some(o) = output.as_object_mut() {
        if o.contains_key("token") {
            o.insert("token".into(), json!("(signed run token, not recorded)"));
        }
    }
    coworker_core::telemetry::record_io(&span, &input, &json!({ "status": result.0.as_u16(), "body": output }));
    result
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

/// A coworker's config: the given version, or the current one.
async fn config_for(state: &AppState, id: &str, version: Option<u32>) -> Result<CoworkerConfig, Refusal> {
    match state.configs.get(id, version).await {
        Ok(Some(c)) => Ok(c),
        Ok(None) => Err(err(StatusCode::BAD_REQUEST, &match version {
            Some(v) => format!("coworker `{id}` has no version {v}"),
            None => format!("unknown coworker `{id}`"),
        })),
        Err(e) => Err(err(StatusCode::SERVICE_UNAVAILABLE, &format!("config store: {e}"))),
    }
}

/// This request's trace context for the internal lookups it makes.
fn here() -> Option<String> {
    coworker_core::telemetry::current_traceparent()
}

async fn from_eval_context(state: &AppState, headers: &HeaderMap, facts: &mut Facts) -> Result<Refusal, Refusal> {
    let header = |n: &str| headers.get(n).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    let ctx = match eval::verify_context(state.eval_key.as_ref(), &header(eval::CONTEXT_HEADER), &header(eval::SIGNATURE_HEADER)) {
        Ok(c) => c,
        Err(EvalError::Disabled) => return Err(err(StatusCode::FORBIDDEN, "this gateway issues no tokens from eval contexts")),
        Err(EvalError::BadSignature) => return Err(err(StatusCode::FORBIDDEN, "eval context signature is invalid")),
        Err(EvalError::BadContext(why)) => return Err(err(StatusCode::BAD_REQUEST, &why)),
    };
    facts.coworker = Some(ctx.coworker.clone());
    facts.requester = ctx.requester.clone();
    facts.audience = Some(ctx.channel.clone().unwrap_or_else(|| "dm".into()));
    // Evals may name a stored version (ADR 0007); otherwise the current one. Paused coworkers
    // still answer evals, so owners can test a change before resuming.
    let cfg = config_for(state, &ctx.coworker, ctx.config_version).await?;
    if cfg.status == Status::Deleted {
        return Err(err(StatusCode::FORBIDDEN, &format!("coworker `{}` is deleted", cfg.id)));
    }
    facts.config_version = Some(cfg.config_version);
    let channel = ctx.channel.clone().filter(|c| !c.is_empty() && c != "dm");
    let claims = claims_for(state, &cfg, ctx.requester.clone(), channel).await?;
    Ok(signed(state, &claims, json!({})))
}

#[derive(Deserialize)]
struct PostRequest {
    post_id: String,
    coworker: String,
    job_id: String,
}

/// The production path (P3-02): everything about the person comes from Mattermost.
async fn from_post(state: &AppState, bearer: &str, body: &[u8], facts: &mut Facts) -> Result<Refusal, Refusal> {
    if let Ok(v) = serde_json::from_slice::<Value>(body) {
        facts.post_id = v["post_id"].as_str().map(str::to_string);
        facts.job_id = v["job_id"].as_str().map(str::to_string);
        facts.coworker = v["coworker"].as_str().map(str::to_string);
    }
    // Who is calling: one of the platform's agent workers, by its Keycloak login (ADR 0010).
    let Some(login) = state.worker_login.as_ref() else {
        return Err(err(StatusCode::FORBIDDEN, "this gateway accepts no worker logins (KEYCLOAK_ISSUER unset)"));
    };
    match login.verify(bearer).await {
        Ok(client) => tracing::Span::current().set_attribute("coworker.token.client", client),
        Err((true, why)) => return Err(err(StatusCode::SERVICE_UNAVAILABLE, &why)),
        Err((false, why)) => return Err(err(StatusCode::UNAUTHORIZED, &format!("not one of the platform's workers: {why}"))),
    }
    let req: PostRequest = serde_json::from_slice(body).map_err(|e| err(StatusCode::BAD_REQUEST, &format!("expected {{post_id, coworker, job_id}}: {e}")))?;
    // The coworker's current config: paused or deleted coworkers get no token (ADR 0010).
    let cfg = config_for(state, &req.coworker, None).await?;
    facts.config_version = Some(cfg.config_version);
    match cfg.status {
        Status::Active => {}
        Status::Paused => return Err(err(StatusCode::FORBIDDEN, &format!("{} is paused by its owner", cfg.display_name))),
        Status::Deleted => return Err(err(StatusCode::FORBIDDEN, &format!("{} was deleted", cfg.display_name))),
    }
    let bot = cfg.bot.clone().ok_or_else(|| err(StatusCode::BAD_REQUEST, &format!("coworker `{}` has no bot", cfg.id)))?;
    let bot = bot.as_str();

    // The post, as Mattermost records it.
    let internal = state.key.sign(&gateway_claims());
    let post = match call_server(state, "mattermost", &internal, "get_post", json!({ "post_id": req.post_id }), here().as_deref()).await.outcome {
        Outcome::Ok(v) => v,
        _ => return Err(err(StatusCode::NOT_FOUND, "no such post")),
    };
    let s = |k: &str| post[k].as_str().unwrap_or_default().to_string();
    // Who wrote it and where: on the record even when the token is refused (ADR 0013).
    facts.requester = Some(s("author")).filter(|a| !a.is_empty());
    facts.audience = Some(if s("channel_type") == "D" { "dm".into() } else { s("channel_name") });
    let check = post_checks(&post, bot, &cfg, coworker_core::queue::now_ms());
    if let Err((status, why)) = check {
        return Err(err(status, &why));
    }

    // One job per post (ADR 0009): the first token creates the record; later tokens only for the
    // same job, while it isn't done, at most 3.
    let queue = state.queue.as_ref().ok_or_else(|| err(StatusCode::SERVICE_UNAVAILABLE, "the job queue (NATS) is not connected"))?;
    let key = coworker_core::queue::kv_key(&format!("{}.{}", req.post_id, cfg.id));
    if queue.post_tokens.create(&key, format!("{}|1", req.job_id).into()).await.is_err() {
        let entry = queue.post_tokens.entry(&key).await.ok().flatten().ok_or_else(|| err(StatusCode::SERVICE_UNAVAILABLE, "post-tokens unreadable"))?;
        let value = String::from_utf8_lossy(&entry.value).to_string();
        let (job, n) = value.split_once('|').map(|(j, n)| (j.to_string(), n.parse::<u32>().unwrap_or(MAX_TOKENS_PER_JOB))).unwrap_or_default();
        if job != req.job_id {
            return Err(err(StatusCode::CONFLICT, "this post already belongs to another job"));
        }
        if coworker_core::queue::get_status(&queue.job_status, &req.job_id).await.state == "done" {
            return Err(err(StatusCode::CONFLICT, "this post was already answered"));
        }
        if n >= MAX_TOKENS_PER_JOB {
            return Err(err(StatusCode::CONFLICT, "too many tokens for this job"));
        }
        queue
            .post_tokens
            .update(&key, format!("{job}|{}", n + 1).into(), entry.revision)
            .await
            .map_err(|_| err(StatusCode::CONFLICT, "another token for this job was issued at the same time"))?;
    }

    let channel = if s("channel_type") == "D" { None } else { Some(s("channel_name")) };
    let claims = claims_for(state, &cfg, Some(s("author")), channel.clone()).await?;
    let question = strip_mention(&s("message"), bot);
    // Thread context (ADR 0011): only for a reply in a thread, read from Mattermost just now.
    let thread = if s("root_id").is_empty() {
        coworker_core::thread::Thread::default()
    } else {
        let budget = std::env::var("THREAD_BUDGET_TOKENS").ok().and_then(|v| v.parse().ok()).unwrap_or(coworker_core::thread::DEFAULT_BUDGET_TOKENS);
        coworker_core::thread::fit(coworker_core::thread::from_mattermost(&post["thread"], bot), budget)
    };
    tracing::info!(event = "token_from_post", post = %req.post_id, job = %req.job_id, coworker = %cfg.id, requester = %s("author"), thread_posts = thread.posts.len(), thread_left_out = thread.left_out);
    Ok(signed(state, &claims, json!({ "question": question, "requester": s("author"), "channel": channel.unwrap_or_else(|| "dm".into()), "thread": thread })))
}

/// The checks on the post itself (ADR 0001, 0006, 0009, 0010). Pure, so it is unit-tested.
fn post_checks(post: &Value, bot: &str, cfg: &CoworkerConfig, now_ms: i64) -> Result<(), (StatusCode, String)> {
    let s = |k: &str| post[k].as_str().unwrap_or_default();
    if post["author_is_bot"].as_bool() == Some(true) || post["from_bot"].as_bool() == Some(true) || !s("type").is_empty() {
        return Err((StatusCode::FORBIDDEN, "bots and system messages get no token".into()));
    }
    let dm_with_bot = s("channel_type") == "D" && post["dm_usernames"].as_array().is_some_and(|a| a.iter().any(|u| u.as_str() == Some(bot)));
    // ADR 0012: in a channel the post itself must @mention the bot (thread replies too);
    // a DM with the bot always counts.
    let addressed = mentions(s("message"), bot) || dm_with_bot;
    if !addressed {
        return Err((StatusCode::FORBIDDEN, "the post is not addressed to this coworker".into()));
    }
    if s("channel_type") != "D" {
        let name = s("channel_name");
        if offlimits::mattermost_channel(name) {
            return Err((StatusCode::FORBIDDEN, offlimits::refusal("The channel", &format!("#{name}"))));
        }
        if !cfg.scope.mattermost_channels.iter().any(|c| c == name) {
            return Err((StatusCode::FORBIDDEN, format!("#{name} is not one of this coworker's channels")));
        }
    }
    let age = now_ms - post["create_at"].as_i64().unwrap_or(0);
    if age > MAX_POST_AGE_MS {
        return Err((StatusCode::FORBIDDEN, "the post is more than 24 hours old".into()));
    }
    Ok(())
}

/// `@bot` as a whole word (not `@bot-two`).
fn mentions(text: &str, bot: &str) -> bool {
    let lower = text.to_lowercase();
    let needle = format!("@{}", bot.to_lowercase());
    lower.match_indices(&needle).any(|(i, _)| !lower[i + needle.len()..].chars().next().is_some_and(|c| c.is_alphanumeric() || "._-".contains(c)))
}

/// The question without the bot's mention: "@kraki who owns X?" -> "who owns X?".
fn strip_mention(text: &str, bot: &str) -> String {
    let re = regex_lite_strip(text, bot);
    if re.trim().is_empty() { text.trim().to_string() } else { re.trim().to_string() }
}

fn regex_lite_strip(text: &str, bot: &str) -> String {
    let needle = format!("@{bot}");
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.to_lowercase().find(&needle.to_lowercase()) {
        out.push_str(&rest[..i]);
        rest = &rest[i + needle.len()..];
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Identity map and audience, then the claims (shared by both paths).
async fn claims_for(state: &AppState, cfg: &CoworkerConfig, requester: Option<String>, channel: Option<String>) -> Result<RunClaims, Refusal> {
    let internal = state.key.sign(&gateway_claims());
    // Identity map: the requester's email links their accounts in the other systems.
    let email = match &requester {
        Some(username) => match call_server(state, "mattermost", &internal, "whois", json!({ "username": username }), here().as_deref()).await.outcome {
            Outcome::Ok(v) => v["email"].as_str().map(str::to_string),
            _ => return Err(err(StatusCode::FORBIDDEN, &format!("unknown requester `{username}`"))),
        },
        None => None,
    };
    // Audience: who will see the reply.
    let audience = match channel.as_deref() {
        None => Audience { kind: if requester.is_some() { "dm" } else { "none" }.into(), channel: None, channel_type: Some("D".into()) },
        Some(ch) => match call_server(state, "mattermost", &internal, "channel_info", json!({ "channel": ch }), here().as_deref()).await.outcome {
            Outcome::Ok(v) => Audience { kind: "channel".into(), channel: Some(ch.to_string()), channel_type: v["type"].as_str().map(str::to_string) },
            _ => return Err(err(StatusCode::BAD_REQUEST, &format!("unknown channel `{ch}`"))),
        },
    };
    let iat = now();
    Ok(RunClaims {
        sub: requester,
        email,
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

fn signed(state: &AppState, claims: &RunClaims, extra: Value) -> Refusal {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn post(over: Value) -> Value {
        let mut p = json!({
            "message": "@kraki who owns api-gateway?", "create_at": 1_000_000, "type": "", "from_bot": false,
            "author": "lee.kowalski", "author_is_bot": false, "channel_name": "eng-all", "channel_type": "O",
            "dm_usernames": [], "root_id": "", "root_author": "", "root_message": ""
        });
        if let (Value::Object(a), Value::Object(b)) = (&mut p, over) {
            a.extend(b);
        }
        p
    }

    #[test]
    fn a_mention_in_a_coworker_channel_passes() {
        let cfg = coworker_core::config::find_seed("eng-api-gateway").unwrap();
        assert!(post_checks(&post(json!({})), "kraki", &cfg, 1_000_500).is_ok());
    }

    #[test]
    fn refusals() {
        let cfg = coworker_core::config::find_seed("eng-api-gateway").unwrap();
        let why = |over: Value, now: i64| post_checks(&post(over), "kraki", &cfg, now).unwrap_err().1;
        assert!(why(json!({ "author_is_bot": true }), 1_000_500).contains("bots"));
        assert!(why(json!({ "message": "who owns api-gateway?" }), 1_000_500).contains("not addressed"));
        assert!(why(json!({ "message": "@kraki-two hi" }), 1_000_500).contains("not addressed"));
        assert!(why(json!({ "channel_name": "payroll" }), 1_000_500).contains("off limits"));
        assert!(why(json!({ "channel_name": "random" }), 1_000_500).contains("not one of this coworker's channels"));
        assert!(why(json!({}), 1_000_000 + MAX_POST_AGE_MS + 1).contains("24 hours"));
    }

    #[test]
    fn dms_and_mentions_in_threads_count_as_addressed() {
        let cfg = coworker_core::config::find_seed("eng-api-gateway").unwrap();
        let dm = post(json!({ "message": "who owns api-gateway?", "channel_type": "D", "channel_name": "x__y", "dm_usernames": ["lee.kowalski", "kraki"] }));
        assert!(post_checks(&dm, "kraki", &cfg, 1_000_500).is_ok());
        let mentioned = post(json!({ "message": "@kraki and billing?", "root_id": "r1", "root_author": "kraki" }));
        assert!(post_checks(&mentioned, "kraki", &cfg, 1_000_500).is_ok());
        // ADR 0012: a thread reply without a mention isn't addressed, even under the bot's answer.
        let unmentioned = post(json!({ "message": "and billing?", "root_id": "r1", "root_author": "kraki", "root_message": "@kraki who owns x?" }));
        assert!(post_checks(&unmentioned, "kraki", &cfg, 1_000_500).unwrap_err().1.contains("not addressed"));
    }

    #[test]
    fn the_question_loses_the_mention() {
        assert_eq!(strip_mention("@kraki  who owns api-gateway?", "kraki"), "who owns api-gateway?");
        assert_eq!(strip_mention("hey @Kraki, runbook?", "kraki"), "hey , runbook?");
    }
}
