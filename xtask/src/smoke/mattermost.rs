//! Mattermost for the smoke suites: sign in as a seeded user, call the API, wait for the bot's
//! answer in a thread.

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub(crate) const MM: &str = "http://localhost:8065";

pub(crate) const USER_PASSWORD: &str = "Foo-User-2026!";

pub(crate) fn login(user: &str) -> Result<(String, String)> {
    let resp = ureq::post(&format!("{MM}/api/v4/users/login"))
        .send_json(json!({ "login_id": user, "password": USER_PASSWORD }))
        .with_context(|| format!("signing in as {user} (is the stack up?)"))?;
    let token = resp.header("Token").context("no session token")?.to_string();
    let me: Value = resp.into_json()?;
    Ok((token, me["id"].as_str().unwrap_or_default().to_string()))
}

pub(crate) fn get(token: &str, path: &str) -> Result<Value> {
    Ok(ureq::get(&format!("{MM}{path}")).set("Authorization", &format!("Bearer {token}")).call().with_context(|| format!("GET {path}"))?.into_json()?)
}

pub(crate) fn post(token: &str, path: &str, body: Value) -> Result<Value> {
    Ok(ureq::post(&format!("{MM}{path}")).set("Authorization", &format!("Bearer {token}")).send_json(body).with_context(|| format!("POST {path}"))?.into_json()?)
}

/// Waits for the bot's answer in the thread of `post_id`, posted after `after` (ms).
pub(crate) fn wait_for_answer(token: &str, bot_id: &str, post_id: &str, after: i64, timeout: Duration) -> Result<String> {
    wait_for_answer_and_steps(token, bot_id, post_id, after, timeout).map(|(answer, _)| answer)
}

/// The answer, and the progress texts seen while waiting for it (P3.2-02).
pub(crate) fn wait_for_answer_and_steps(token: &str, bot_id: &str, post_id: &str, after: i64, timeout: Duration) -> Result<(String, Vec<String>)> {
    let token = token.to_string();
    let start = Instant::now();
    let mut saw_hourglass = false;
    let mut steps: Vec<String> = Vec::new();
    while start.elapsed() < timeout {
        std::thread::sleep(Duration::from_secs(2));
        if !saw_hourglass {
            let reactions = get(&token, &format!("/api/v4/posts/{post_id}/reactions")).unwrap_or(Value::Null);
            if reactions.as_array().is_some_and(|a| a.iter().any(|r| r["emoji_name"] == "hourglass_flowing_sand")) {
                saw_hourglass = true;
                println!("  ⏳ after {:.0}s (the connector queued it)", start.elapsed().as_secs_f32());
            }
        }
        let thread = get(&token, &format!("/api/v4/posts/{post_id}/thread"))?;
        let replies: Vec<&Value> = thread["posts"]
            .as_object()
            .map(|m| m.values().filter(|p| p["user_id"].as_str() == Some(bot_id) && p["root_id"].as_str() == Some(post_id) && p["create_at"].as_i64().unwrap_or(0) > after).collect())
            .unwrap_or_default();
        for p in replies.iter().filter(|p| is_progress(p)) {
            let text = p["message"].as_str().unwrap_or_default().to_string();
            if steps.last() != Some(&text) {
                println!("  progress after {:.0}s: {text}", start.elapsed().as_secs_f32());
                steps.push(text);
            }
        }
        // Neither the "I'm delayed" note nor a progress post is the answer.
        if let Some(r) = replies.iter().find(|p| !is_progress(p) && !p["message"].as_str().unwrap_or_default().starts_with("I'm delayed")) {
            println!("  answer after {:.0}s", start.elapsed().as_secs_f32());
            return Ok((r["message"].as_str().unwrap_or_default().to_string(), steps));
        }
    }
    bail!("no answer within {}s", timeout.as_secs())
}

pub(crate) fn is_progress(post: &Value) -> bool {
    !post["props"]["coworker_progress"].is_null()
}
