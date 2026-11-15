//! The production path (P3-02): an agent worker sends a post id; everything about the person
//! comes from Mattermost.

use super::{Answer, Facts, ask_mattermost, claims_for, config_for, err, signed};
use crate::state::AppState;
use crate::worker_login::LoginError;
use axum::http::StatusCode;
use coworker_core::config::{CoworkerConfig, Status};
use coworker_core::mcp::Outcome;
use coworker_core::offlimits;
use coworker_core::queue::{self, JobState};
use coworker_core::thread::{self, Thread};
use serde::Deserialize;
use serde_json::{Value, json};
use tracing_opentelemetry::OpenTelemetrySpanExt;

/// Posts older than this get no token (ADR 0009: jobs may wait through an outage).
const MAX_POST_AGE_MS: i64 = 24 * 3600 * 1000;
/// Tokens per job: a run that outlives its token, or a retry after an outage (ADR 0009).
const MAX_TOKENS_PER_JOB: u32 = 3;

#[derive(Deserialize)]
struct PostRequest {
    post_id: String,
    coworker: String,
    job_id: String,
}

pub(super) async fn from_post(state: &AppState, bearer: &str, body: &[u8], facts: &mut Facts) -> Result<Answer, Answer> {
    note_request(facts, body);
    verify_worker(state, bearer).await?;
    let req: PostRequest = serde_json::from_slice(body).map_err(|e| err(StatusCode::BAD_REQUEST, &format!("expected {{post_id, coworker, job_id}}: {e}")))?;
    let cfg = active_config(state, &req.coworker, facts).await?;
    let bot = cfg.bot.clone().ok_or_else(|| err(StatusCode::BAD_REQUEST, &format!("coworker `{}` has no bot", cfg.id)))?;
    let post = read_post(state, &req.post_id).await?;
    let field = |k: &str| post[k].as_str().unwrap_or_default().to_string();
    // Who wrote it and where: on the record even when the token is refused (ADR 0013).
    facts.requester = Some(field("author")).filter(|a| !a.is_empty());
    let channel = (field("channel_type") != "D").then(|| field("channel_name"));
    facts.audience = Some(channel.clone().unwrap_or_else(|| "dm".into()));
    post_checks(&post, &bot, &cfg, queue::now_ms()).map_err(|(status, why)| err(status, &why))?;
    claim_post(state, &req, &cfg.id).await?;
    let claims = claims_for(state, &cfg, Some(field("author")), channel.clone()).await?;
    let thread = thread_of(&post, &bot, state.thread_budget_tokens);
    tracing::info!(event = "token_from_post", post = %req.post_id, job = %req.job_id, coworker = %cfg.id, requester = %field("author"), thread_posts = thread.posts.len(), thread_left_out = thread.left_out);
    let extra = json!({ "question": strip_mention(&field("message"), &bot), "requester": field("author"), "channel": channel.unwrap_or_else(|| "dm".into()), "thread": thread });
    Ok(signed(state, &claims, extra))
}

/// What the request names, on the record even if it is malformed.
fn note_request(facts: &mut Facts, body: &[u8]) {
    let Ok(v) = serde_json::from_slice::<Value>(body) else { return };
    facts.post_id = v["post_id"].as_str().map(str::to_string);
    facts.job_id = v["job_id"].as_str().map(str::to_string);
    facts.coworker = v["coworker"].as_str().map(str::to_string);
}

/// Who is calling: one of the platform's agent workers, by its Keycloak login (ADR 0010).
async fn verify_worker(state: &AppState, bearer: &str) -> Result<(), Answer> {
    let Some(login) = state.worker_login.as_ref() else {
        return Err(err(StatusCode::FORBIDDEN, "this gateway accepts no worker logins (KEYCLOAK_ISSUER unset)"));
    };
    match login.verify(bearer).await {
        Ok(client) => {
            tracing::Span::current().set_attribute("coworker.token.client", client);
            Ok(())
        }
        Err(LoginError::Unavailable(why)) => Err(err(StatusCode::SERVICE_UNAVAILABLE, &why)),
        Err(LoginError::Refused(why)) => Err(err(StatusCode::UNAUTHORIZED, &format!("not one of the platform's workers: {why}"))),
    }
}

/// The coworker's current config: paused or deleted coworkers get no token (ADR 0010).
async fn active_config(state: &AppState, coworker: &str, facts: &mut Facts) -> Result<CoworkerConfig, Answer> {
    let cfg = config_for(state, coworker, None).await?;
    facts.config_version = Some(cfg.config_version);
    match cfg.status {
        Status::Active => Ok(cfg),
        Status::Paused => Err(err(StatusCode::FORBIDDEN, &format!("{} is paused by its owner", cfg.display_name))),
        Status::Deleted => Err(err(StatusCode::FORBIDDEN, &format!("{} was deleted", cfg.display_name))),
    }
}

/// The post, as Mattermost records it.
async fn read_post(state: &AppState, post_id: &str) -> Result<Value, Answer> {
    match ask_mattermost(state, "get_post", json!({ "post_id": post_id })).await {
        Outcome::Ok(v) => Ok(v),
        _ => Err(err(StatusCode::NOT_FOUND, "no such post")),
    }
}

/// One job per post (ADR 0009): the first token creates the record; later tokens only for the
/// same job, while it isn't done, at most 3.
async fn claim_post(state: &AppState, req: &PostRequest, coworker: &str) -> Result<(), Answer> {
    let q = state.queue.as_ref().ok_or_else(|| err(StatusCode::SERVICE_UNAVAILABLE, "the job queue (NATS) is not connected"))?;
    let key = queue::kv_key(&format!("{}.{coworker}", req.post_id));
    if q.post_tokens.create(&key, format!("{}|1", req.job_id).into()).await.is_ok() {
        return Ok(());
    }
    let entry = q.post_tokens.entry(&key).await.ok().flatten().ok_or_else(|| err(StatusCode::SERVICE_UNAVAILABLE, "post-tokens unreadable"))?;
    let value = String::from_utf8_lossy(&entry.value).to_string();
    let (job, n) = value.split_once('|').map(|(j, n)| (j.to_string(), n.parse::<u32>().unwrap_or(MAX_TOKENS_PER_JOB))).unwrap_or_default();
    if job != req.job_id {
        return Err(err(StatusCode::CONFLICT, "this post already belongs to another job"));
    }
    if queue::get_status(&q.job_status, &req.job_id).await.is(JobState::Done) {
        return Err(err(StatusCode::CONFLICT, "this post was already answered"));
    }
    if n >= MAX_TOKENS_PER_JOB {
        return Err(err(StatusCode::CONFLICT, "too many tokens for this job"));
    }
    q.post_tokens
        .update(&key, format!("{job}|{}", n + 1).into(), entry.revision)
        .await
        .map(drop)
        .map_err(|_| err(StatusCode::CONFLICT, "another token for this job was issued at the same time"))
}

/// Thread context (ADR 0011): only for a reply in a thread, read from Mattermost just now.
fn thread_of(post: &Value, bot: &str, budget: usize) -> Thread {
    if post["root_id"].as_str().unwrap_or_default().is_empty() {
        return Thread::default();
    }
    thread::fit(thread::from_mattermost(&post["thread"], bot), budget)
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
    if !mentions(s("message"), bot) && !dm_with_bot {
        return Err((StatusCode::FORBIDDEN, "the post is not addressed to this coworker".into()));
    }
    if s("channel_type") != "D" {
        channel_allowed(s("channel_name"), cfg)?;
    }
    if now_ms - post["create_at"].as_i64().unwrap_or(0) > MAX_POST_AGE_MS {
        return Err((StatusCode::FORBIDDEN, "the post is more than 24 hours old".into()));
    }
    Ok(())
}

fn channel_allowed(name: &str, cfg: &CoworkerConfig) -> Result<(), (StatusCode, String)> {
    if offlimits::mattermost_channel(name) {
        return Err((StatusCode::FORBIDDEN, offlimits::refusal("The channel", &format!("#{name}"))));
    }
    if !cfg.scope.mattermost_channels.iter().any(|c| c == name) {
        return Err((StatusCode::FORBIDDEN, format!("#{name} is not one of this coworker's channels")));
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
    let stripped = without_mentions(text, bot);
    if stripped.trim().is_empty() { text.trim().to_string() } else { stripped.trim().to_string() }
}

fn without_mentions(text: &str, bot: &str) -> String {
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
