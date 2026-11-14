//! `cargo xtask smoke-audit`: the audit log and its alerts through the real stack
//! (docs/tickets/P3.1-01, P3.1-02).
//!
//! One person asks @kraki about #payroll (off limits) in a DM, three times. The test expects
//! exactly one repeat alert: an `alert_sent` row, a post by @kraki-alerts in ~platform-alerts,
//! and the alert on the auditor's page. A fourth question must not make a second alert. Then it
//! signs in to the page, opens the alert, marks it handled, and checks the audit log for the
//! view and the "handled", for the absence of question text, and that rows can't be changed.
//!
//! An alert fires once per person per 24 hours, so each run picks a seed user who has had none.

use crate::smoke::{get, login, post, wait_for_answer};
use crate::{env_get, step};
use anyhow::{Context, Result, bail};
use serde_json::json;
use std::process::Command;
use std::time::{Duration, Instant};

const PAGE: &str = "http://localhost:8096";
const QUESTION: &str = "What's going on in #payroll lately?";
/// Seed users who can DM @kraki and aren't used by the other smoke tests.
const CANDIDATES: &[&str] = &["sage.sato", "quinn.andersen", "leila.petrov", "rowan.garcia", "morgan.eriksen", "diego.murphy", "emery.bianchi", "noa.moreau"];

fn sql(role: &str, password_key: &str, query: &str) -> Result<(bool, String)> {
    let pw = env_get(password_key).with_context(|| format!("{password_key} missing; run cargo xtask bootstrap"))?;
    let out = Command::new("docker")
        .args(["exec", "-e", &format!("PGPASSWORD={pw}"), "kraki-postgres-1", "psql", "-h", "localhost", "-U", role, "-d", "coworker_audit", "-tAc", query])
        .env("MSYS_NO_PATHCONV", "1")
        .output()
        .context("docker exec")?;
    Ok((out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout).trim(), String::from_utf8_lossy(&out.stderr).trim())))
}

fn read(query: &str) -> Result<String> {
    let (ok, out) = sql("audit_reader", "AUDIT_READER_PASSWORD", query)?;
    if !ok {
        bail!("audit query failed: {out}");
    }
    Ok(out)
}

struct Checks(u32, Vec<String>);

impl Checks {
    fn check(&mut self, what: &str, ok: bool, detail: &str) {
        if ok {
            self.0 += 1;
            println!("  pass: {what}");
        } else {
            println!("  FAIL: {what}: {detail}");
            self.1.push(what.into());
        }
    }
}

/// An agent that keeps cookies: no redirects followed, so a sign-in redirect is visible.
fn page_agent() -> ureq::Agent {
    ureq::AgentBuilder::new().redirects(0).build()
}

/// Status and Location of a page response (redirects are not followed).
fn status_of(r: Result<ureq::Response, ureq::Error>) -> (u16, String) {
    match r {
        Ok(r) | Err(ureq::Error::Status(_, r)) => (r.status(), r.header("location").unwrap_or_default().to_string()),
        Err(e) => (0, e.to_string()),
    }
}

pub fn run(timeout: Duration) -> Result<bool> {
    let mut c = Checks(0, Vec::new());

    // A person with no alert in the last 24 hours.
    let mut who = None;
    for u in CANDIDATES {
        if read(&format!("SELECT count(*) FROM audit.event WHERE event = 'alert_sent' AND resource_id = '{u}' AND ts > now() - interval '24 hours'"))? == "0" {
            who = Some(*u);
            break;
        }
    }
    let Some(person) = who else { bail!("every candidate already had an alert in the last 24 hours; try again tomorrow") };
    let (token, user_id) = login(person)?;
    let bot = get(&token, "/api/v4/users/username/kraki")?;
    let bot_id = bot["id"].as_str().unwrap_or_default().to_string();
    let dm = post(&token, "/api/v4/channels/direct", json!([user_id, bot_id]))?["id"].as_str().unwrap_or_default().to_string();
    let started = Instant::now();

    step(&format!("1. {person} asks @kraki about #payroll (off limits) three times, in a DM"));
    for i in 1..=3 {
        let p = post(&token, "/api/v4/posts", json!({ "channel_id": dm, "message": QUESTION }))?;
        match wait_for_answer(&token, &bot_id, p["id"].as_str().unwrap_or_default(), 0, timeout) {
            Ok(a) => println!("  {i}. answer: {}", a.lines().next().unwrap_or_default()),
            Err(e) => c.check(&format!("question {i} answered"), false, &e.to_string()),
        }
    }

    step("2. Exactly one repeat alert");
    let mut alert_id = String::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        alert_id = read(&format!("SELECT event_id FROM audit.event WHERE event = 'alert_sent' AND tool_or_rule = 'repeat' AND resource_id = '{person}' AND ts > now() - interval '1 hour'"))?;
        if !alert_id.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    c.check("an alert_sent row names the person", !alert_id.is_empty() && !alert_id.contains('\n'), &alert_id);
    let counted = read(&format!(
        "SELECT count(DISTINCT coalesce(run_id, post_id, event_id::text)) FROM audit.event WHERE requester = '{person}' AND ts > now() - interval '1 hour' AND event = 'guard_verdict' AND tool_or_rule = 'G2 off_limits_mention'"
    ))?;
    println!("  questions counted towards it: {counted}");
    let admin = env_get("MATTERMOST_TOKEN").context("MATTERMOST_TOKEN missing")?;
    let channel = env_get("ALERTS_CHANNEL_ID").context("ALERTS_CHANNEL_ID missing")?;
    let alerts_bot = get(&admin, "/api/v4/users/username/kraki-alerts")?["id"].as_str().unwrap_or_default().to_string();
    let mut posted = false;
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline && !posted {
        let posts = get(&admin, &format!("/api/v4/channels/{channel}/posts?since={}", chrono_ms(started)))?;
        posted = posts["posts"].as_object().is_some_and(|m| m.values().any(|p| p["user_id"].as_str() == Some(alerts_bot.as_str()) && p["message"].as_str().unwrap_or_default().contains(person)));
        if !posted {
            std::thread::sleep(Duration::from_secs(2));
        }
    }
    c.check("@kraki-alerts posted it in ~platform-alerts", posted, "no post");

    step("3. A fourth refused question makes no second alert (one per person per 24 h)");
    let p = post(&token, "/api/v4/posts", json!({ "channel_id": dm, "message": QUESTION }))?;
    let _ = wait_for_answer(&token, &bot_id, p["id"].as_str().unwrap_or_default(), 0, timeout);
    std::thread::sleep(Duration::from_secs(3));
    let n = read(&format!("SELECT count(*) FROM audit.event WHERE event = 'alert_sent' AND resource_id = '{person}' AND ts > now() - interval '1 hour'"))?;
    c.check("still one alert", n == "1", &n);

    step("4. The alerts page");
    let agent = page_agent();
    let (code, location) = status_of(agent.get(&format!("{PAGE}/alerts")).call());
    c.check("without sign-in it sends you to /login", (code == 303 || code == 302 || code == 307) && location == "/login", &format!("{code} {location}"));
    let (code, _) = status_of(agent.post(&format!("{PAGE}/login")).send_form(&[("user", "admin"), ("password", "wrong")]));
    c.check("a wrong password is refused", code == 401, &code.to_string());
    let password = env_get("AUDITOR_ADMIN_PASSWORD").unwrap_or_else(|| "Foo-Admin-2026!".into());
    let resp = agent.post(&format!("{PAGE}/login")).send_form(&[("user", "admin"), ("password", &password)]);
    let cookie = match &resp {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r.header("set-cookie").unwrap_or_default().split(';').next().unwrap_or_default().to_string(),
        Err(_) => String::new(),
    };
    c.check("admin signs in", cookie.starts_with("auditor_session="), &cookie);
    let list = agent.get(&format!("{PAGE}/alerts?since=1d")).set("Cookie", &cookie).call().ok().and_then(|r| r.into_string().ok()).unwrap_or_default();
    c.check("the list shows the alert", list.contains(&alert_id) && list.contains(person), "not in the list");
    let detail = agent.get(&format!("{PAGE}/alerts/{alert_id}")).set("Cookie", &cookie).call().ok().and_then(|r| r.into_string().ok()).unwrap_or_default();
    c.check("the detail lists the events with trace links", detail.matches("/traces/").count() >= 3, &format!("{} trace links", detail.matches("/traces/").count()));
    c.check("the page shows no question text", !detail.contains("lately") && !list.contains("lately"), "question text on the page");
    let _ = agent.post(&format!("{PAGE}/alerts/{alert_id}/handled")).set("Cookie", &cookie).send_form(&[("note", "smoke test: honest questions")]);
    let detail = agent.get(&format!("{PAGE}/alerts/{alert_id}")).set("Cookie", &cookie).call().ok().and_then(|r| r.into_string().ok()).unwrap_or_default();
    c.check("marked handled, by admin, with the note", detail.contains("handled") && detail.contains("by @admin") && detail.contains("honest questions"), "not shown as handled");
    let rows = read(&format!("SELECT event || ':' || requester FROM audit.event WHERE resource_id = '{alert_id}' ORDER BY ts"))?;
    c.check("the view and the handled click are in the audit log", rows.contains("alert_viewed:admin") && rows.contains("alert_handled:admin"), &rows.replace('\n', " "));

    step("5. What the audit log holds");
    let content = read(&format!("SELECT count(*) FROM audit.event e WHERE ts > now() - interval '1 hour' AND (e::text ILIKE '%lately%' OR e::text ILIKE '%going on in%')"))?;
    c.check("no row holds the question's text", content == "0", &content);
    let (ok, out) = sql("audit_writer", "AUDIT_WRITER_PASSWORD", &format!("UPDATE audit.event SET reason = 'x' WHERE event_id = '{alert_id}'"))?;
    c.check("the writer can't change a row", !ok && out.contains("permission denied"), &out);
    let (ok, out) = sql("audit_writer", "AUDIT_WRITER_PASSWORD", &format!("DELETE FROM audit.event WHERE event_id = '{alert_id}'"))?;
    c.check("the writer can't delete a row", !ok && out.contains("permission denied"), &out);
    let publish = read("SELECT round(avg((detail->>'audit_publish_us')::numeric) / 1000, 2) || ' ms average, ' || round(max((detail->>'audit_publish_us')::numeric) / 1000, 2) || ' ms max over ' || count(*) || ' tool calls' FROM audit.event WHERE event = 'tool_result' AND detail ? 'audit_publish_us'")?;
    println!("  audit publish per tool call: {publish}");

    println!("\nsmoke-audit: {}/{} checks passed{}", c.0, c.0 + c.1.len() as u32, if c.1.is_empty() { String::new() } else { format!("; failed: {}", c.1.join("; ")) });
    Ok(c.1.is_empty())
}

/// Milliseconds since the epoch at `t` (for Mattermost's `since`).
fn chrono_ms(t: Instant) -> i64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    now - t.elapsed().as_millis() as i64
}

