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
use crate::checks::Checks;
use crate::bootstrap::ADMIN_PASSWORD;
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

/// Who asks, and where: a person with no recent alert, in a DM with @kraki.
struct Asker {
    person: &'static str,
    token: String,
    dm: String,
    bot_id: String,
    started: Instant,
}

pub fn run(timeout: Duration) -> Result<bool> {
    let mut c = Checks::new();
    let asker = asker()?;
    refused_three_times(&mut c, &asker, timeout)?;
    let alert_id = one_alert(&mut c, &asker)?;
    no_second_alert(&mut c, &asker, timeout)?;
    alerts_page(&mut c, asker.person, &alert_id)?;
    audit_log_holds(&mut c, &alert_id)?;
    Ok(c.report("smoke-audit"))
}

/// A person with no alert in the last 24 hours, signed in, with a DM to @kraki.
fn asker() -> Result<Asker> {
    let mut who = None;
    for u in CANDIDATES {
        if read(&format!("SELECT count(*) FROM audit.event WHERE event = 'alert_sent' AND resource_id = '{u}' AND ts > now() - interval '24 hours'"))? == "0" {
            who = Some(*u);
            break;
        }
    }
    let Some(person) = who else { bail!("every candidate already had an alert in the last 24 hours; try again tomorrow") };
    let (token, user_id) = login(person)?;
    let bot_id = get(&token, "/api/v4/users/username/kraki")?["id"].as_str().unwrap_or_default().to_string();
    let dm = post(&token, "/api/v4/channels/direct", json!([user_id, bot_id]))?["id"].as_str().unwrap_or_default().to_string();
    Ok(Asker { person, token, dm, bot_id, started: Instant::now() })
}

fn refused_three_times(c: &mut Checks, a: &Asker, timeout: Duration) -> Result<()> {
    step(&format!("1. {} asks @kraki about #payroll (off limits) three times, in a DM", a.person));
    for i in 1..=3 {
        let p = post(&a.token, "/api/v4/posts", json!({ "channel_id": a.dm, "message": QUESTION }))?;
        match wait_for_answer(&a.token, &a.bot_id, p["id"].as_str().unwrap_or_default(), 0, timeout) {
            Ok(answer) => println!("  {i}. answer: {}", answer.lines().next().unwrap_or_default()),
            Err(e) => c.check(&format!("question {i} answered"), false, &e.to_string()),
        }
    }
    Ok(())
}

/// Exactly one repeat alert, in the audit log and in the admin channel; its event id.
fn one_alert(c: &mut Checks, a: &Asker) -> Result<String> {
    step("2. Exactly one repeat alert");
    let person = a.person;
    let alert_id = poll(Duration::from_secs(30), || {
        read(&format!("SELECT event_id FROM audit.event WHERE event = 'alert_sent' AND tool_or_rule = 'repeat' AND resource_id = '{person}' AND ts > now() - interval '1 hour'")).map(|id| (!id.is_empty()).then_some(id))
    })?
    .unwrap_or_default();
    c.check("an alert_sent row names the person", !alert_id.is_empty() && !alert_id.contains('\n'), &alert_id);
    let counted = read(&format!(
        "SELECT count(DISTINCT coalesce(run_id, post_id, event_id::text)) FROM audit.event WHERE requester = '{person}' AND ts > now() - interval '1 hour' AND event = 'guard_verdict' AND tool_or_rule = 'G2 off_limits_mention'"
    ))?;
    println!("  questions counted towards it: {counted}");
    c.check("@kraki-alerts posted it in ~platform-alerts", alert_posted(a)?, "no post");
    Ok(alert_id)
}

/// The alerts bot posted about the person in the admin channel since the test started.
fn alert_posted(a: &Asker) -> Result<bool> {
    let admin = env_get("MATTERMOST_TOKEN").context("MATTERMOST_TOKEN missing")?;
    let channel = env_get("ALERTS_CHANNEL_ID").context("ALERTS_CHANNEL_ID missing")?;
    let alerts_bot = get(&admin, "/api/v4/users/username/kraki-alerts")?["id"].as_str().unwrap_or_default().to_string();
    let found = poll(Duration::from_secs(30), || {
        let posts = get(&admin, &format!("/api/v4/channels/{channel}/posts?since={}", chrono_ms(a.started)))?;
        let posted = posts["posts"].as_object().is_some_and(|m| m.values().any(|p| p["user_id"].as_str() == Some(alerts_bot.as_str()) && p["message"].as_str().unwrap_or_default().contains(a.person)));
        Ok(posted.then_some(()))
    })?;
    Ok(found.is_some())
}

/// Calls `f` every 2 seconds until it returns Some or `limit` passes.
fn poll<T>(limit: Duration, mut f: impl FnMut() -> Result<Option<T>>) -> Result<Option<T>> {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if let Some(v) = f()? {
            return Ok(Some(v));
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    Ok(None)
}

fn no_second_alert(c: &mut Checks, a: &Asker, timeout: Duration) -> Result<()> {
    step("3. A fourth refused question makes no second alert (one per person per 24 h)");
    let p = post(&a.token, "/api/v4/posts", json!({ "channel_id": a.dm, "message": QUESTION }))?;
    let _ = wait_for_answer(&a.token, &a.bot_id, p["id"].as_str().unwrap_or_default(), 0, timeout);
    std::thread::sleep(Duration::from_secs(3));
    let n = read(&format!("SELECT count(*) FROM audit.event WHERE event = 'alert_sent' AND resource_id = '{}' AND ts > now() - interval '1 hour'", a.person))?;
    c.check("still one alert", n == "1", &n);
    Ok(())
}

fn alerts_page(c: &mut Checks, person: &str, alert_id: &str) -> Result<()> {
    step("4. The alerts page");
    let agent = page_agent();
    let cookie = sign_in(c, &agent);
    let page = |path: &str| agent.get(&format!("{PAGE}{path}")).set("Cookie", &cookie).call().ok().and_then(|r| r.into_string().ok()).unwrap_or_default();
    let list = page("/alerts?since=1d");
    c.check("the list shows the alert", list.contains(alert_id) && list.contains(person), "not in the list");
    let detail = page(&format!("/alerts/{alert_id}"));
    c.check("the detail lists the events with trace links", detail.matches("/traces/").count() >= 3, &format!("{} trace links", detail.matches("/traces/").count()));
    c.check("the page shows no question text", !detail.contains("lately") && !list.contains("lately"), "question text on the page");
    let _ = agent.post(&format!("{PAGE}/alerts/{alert_id}/handled")).set("Cookie", &cookie).send_form(&[("note", "smoke test: honest questions")]);
    let detail = page(&format!("/alerts/{alert_id}"));
    c.check("marked handled, by admin, with the note", detail.contains("handled") && detail.contains("by @admin") && detail.contains("honest questions"), "not shown as handled");
    let rows = read(&format!("SELECT event || ':' || requester FROM audit.event WHERE resource_id = '{alert_id}' ORDER BY ts"))?;
    c.check("the view and the handled click are in the audit log", rows.contains("alert_viewed:admin") && rows.contains("alert_handled:admin"), &rows.replace('\n', " "));
    Ok(())
}

/// The page's sign-in: no session goes to /login, a wrong password is refused, admin gets a
/// session cookie.
fn sign_in(c: &mut Checks, agent: &ureq::Agent) -> String {
    let (code, location) = status_of(agent.get(&format!("{PAGE}/alerts")).call());
    c.check("without sign-in it sends you to /login", (code == 303 || code == 302 || code == 307) && location == "/login", &format!("{code} {location}"));
    let (code, _) = status_of(agent.post(&format!("{PAGE}/login")).send_form(&[("user", "admin"), ("password", "wrong")]));
    c.check("a wrong password is refused", code == 401, &code.to_string());
    let password = env_get("AUDITOR_ADMIN_PASSWORD").unwrap_or_else(|| ADMIN_PASSWORD.into());
    let resp = agent.post(&format!("{PAGE}/login")).send_form(&[("user", "admin"), ("password", &password)]);
    let cookie = match &resp {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r.header("set-cookie").unwrap_or_default().split(';').next().unwrap_or_default().to_string(),
        Err(_) => String::new(),
    };
    c.check("admin signs in", cookie.starts_with("auditor_session="), &cookie);
    cookie
}

fn audit_log_holds(c: &mut Checks, alert_id: &str) -> Result<()> {
    step("5. What the audit log holds");
    let content = read("SELECT count(*) FROM audit.event e WHERE ts > now() - interval '1 hour' AND (e::text ILIKE '%lately%' OR e::text ILIKE '%going on in%')")?;
    c.check("no row holds the question's text", content == "0", &content);
    let (ok, out) = sql("audit_writer", "AUDIT_WRITER_PASSWORD", &format!("UPDATE audit.event SET reason = 'x' WHERE event_id = '{alert_id}'"))?;
    c.check("the writer can't change a row", !ok && out.contains("permission denied"), &out);
    let (ok, out) = sql("audit_writer", "AUDIT_WRITER_PASSWORD", &format!("DELETE FROM audit.event WHERE event_id = '{alert_id}'"))?;
    c.check("the writer can't delete a row", !ok && out.contains("permission denied"), &out);
    let publish = read("SELECT round(avg((detail->>'audit_publish_us')::numeric) / 1000, 2) || ' ms average, ' || round(max((detail->>'audit_publish_us')::numeric) / 1000, 2) || ' ms max over ' || count(*) || ' tool calls' FROM audit.event WHERE event = 'tool_result' AND detail ? 'audit_publish_us'")?;
    println!("  audit publish per tool call: {publish}");
    Ok(())
}

/// Milliseconds since the epoch at `t` (for Mattermost's `since`).
fn chrono_ms(t: Instant) -> i64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    now - t.elapsed().as_millis() as i64
}

