//! `cargo xtask smoke-writes`: proposed writes and their approval through real Mattermost and
//! Redmine (docs/tickets/P5-01).
//!
//! noa.tanaka asks @kraki in ~team-eng-api-gateway to file a ticket. The test expects a draft
//! card that only noa can approve. `admin` (a member of the channel) clicks Approve and is
//! refused; noa clicks it and the ticket is filed in Engineering as Kraki's own Redmine user,
//! with "Requested by @noa.tanaka"; a second click files nothing more. A second draft is
//! rejected and nothing is filed. Every step must be in the audit log. The ticket the test
//! filed is deleted at the end, so the seed stays as it was.

use crate::smoke::{get, login, post, wait_for_answer};
use crate::{env_get, step};
use crate::checks::Checks;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::process::Command;
use std::time::{Duration, Instant};

const REDMINE: &str = "http://localhost:3080";
const CHANNEL: &str = "team-eng-api-gateway";
const ASKER: &str = "noa.tanaka";

/// The draft card the bot posted in the thread of `root`: (post id, message).
fn find_card(token: &str, bot_id: &str, root: &str, wait: Duration) -> Option<(String, String)> {
    let start = Instant::now();
    while start.elapsed() < wait {
        if let Ok(thread) = get(token, &format!("/api/v4/posts/{root}/thread")) {
            let card = thread["posts"].as_object().and_then(|m| {
                m.values()
                    .find(|p| p["user_id"].as_str() == Some(bot_id) && p["props"]["attachments"][0]["actions"].as_array().is_some_and(|a| !a.is_empty()))
                    .map(|p| (p["id"].as_str().unwrap_or_default().to_string(), p["message"].as_str().unwrap_or_default().to_string()))
            });
            if card.is_some() {
                return card;
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    None
}

/// Clicks a card button as this user, the way the web app does.
fn click(token: &str, post_id: &str, action: &str) -> Result<()> {
    post(token, &format!("/api/v4/posts/{post_id}/actions/{action}"), json!({}))?;
    Ok(())
}

fn message_of(token: &str, post_id: &str) -> String {
    get(token, &format!("/api/v4/posts/{post_id}")).ok().and_then(|p| p["message"].as_str().map(str::to_string)).unwrap_or_default()
}

fn audit_rows(proposal: &str) -> Result<String> {
    let pw = env_get("AUDIT_READER_PASSWORD").context("AUDIT_READER_PASSWORD missing")?;
    let q = format!("SELECT string_agg(event || ':' || coalesce(requester, ''), ' ' ORDER BY ts) FROM audit.event WHERE detail->>'proposal_id' = '{proposal}'");
    let out = Command::new("docker")
        .args(["exec", "-e", &format!("PGPASSWORD={pw}"), "kraki-postgres-1", "psql", "-h", "localhost", "-U", "audit_reader", "-d", "coworker_audit", "-tAc", &q])
        .env("MSYS_NO_PATHCONV", "1")
        .output()?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Asks for a ticket and returns (question post id, card post id, card text).
fn ask_for_ticket(token: &str, channel_id: &str, bot_id: &str, text: &str, timeout: Duration) -> Result<(String, Option<(String, String)>)> {
    let q = post(token, "/api/v4/posts", json!({ "channel_id": channel_id, "message": text }))?;
    let qid = q["id"].as_str().unwrap_or_default().to_string();
    println!("  {ASKER} posted: {text}");
    let answer = wait_for_answer(token, bot_id, &qid, 0, timeout)?;
    println!("  answer: {}", answer.lines().next().unwrap_or_default());
    Ok((qid.clone(), find_card(token, bot_id, &qid, Duration::from_secs(20))))
}

/// The asker, the admin who tries to approve for them, @kraki and the channel.
struct Scene {
    noa: String,
    admin: String,
    redmine_key: String,
    bot_id: String,
    channel_id: String,
}

pub fn run(timeout: Duration) -> Result<bool> {
    let mut c = Checks::new();
    let s = scene()?;
    step("1. noa asks @kraki to file a ticket: a draft card, nothing filed yet");
    let (_, card) = ask_for_ticket(&s.noa, &s.channel_id, &s.bot_id, "@kraki please file a ticket in Engineering to write a credential rotation runbook for api-gateway", timeout)?;
    let Some((card_id, card_text)) = card else {
        c.check("a draft card appears in the thread", false, "no card");
        c.report("smoke-writes");
        return Ok(false);
    };
    c.check("a draft card appears, which only noa can approve", card_text.contains("only @noa.tanaka can approve"), &card_text);
    someone_else_approves(&mut c, &s, &card_id)?;
    let issue_id = noa_approves(&mut c, &s, &card_id)?;
    every_step_audited(&mut c, &s, &card_id, issue_id)?;
    a_rejected_draft(&mut c, &s, timeout)?;
    clean_up(&s, issue_id);
    Ok(c.report("smoke-writes"))
}

fn scene() -> Result<Scene> {
    let (noa, _) = login(ASKER)?;
    let bot_id = get(&noa, "/api/v4/users/username/kraki")?["id"].as_str().unwrap_or_default().to_string();
    let channel_id = get(&noa, &format!("/api/v4/teams/name/foo/channels/name/{CHANNEL}"))?["id"].as_str().unwrap_or_default().to_string();
    Ok(Scene {
        noa,
        admin: env_get("MATTERMOST_TOKEN").context("MATTERMOST_TOKEN missing")?,
        redmine_key: env_get("REDMINE_API_KEY").context("REDMINE_API_KEY missing")?,
        bot_id,
        channel_id,
    })
}

fn someone_else_approves(c: &mut Checks, s: &Scene, card_id: &str) -> Result<()> {
    step("2. Someone else clicks Approve: refused");
    click(&s.admin, card_id, "approve")?;
    std::thread::sleep(Duration::from_secs(2));
    let after = message_of(&s.noa, card_id);
    c.check("the card is unchanged after admin's click", after.contains("Draft ticket"), &after);
    Ok(())
}

/// noa approves: the ticket is filed as Kraki, says who asked, and can't be filed twice. Its
/// Redmine id.
fn noa_approves(c: &mut Checks, s: &Scene, card_id: &str) -> Result<Option<u64>> {
    step("3. noa clicks Approve: filed as Kraki, with who asked");
    click(&s.noa, card_id, "approve")?;
    std::thread::sleep(Duration::from_secs(3));
    let after = message_of(&s.noa, card_id);
    c.check("the card now says Filed, approved by noa", after.contains("Filed") && after.contains("approved by @noa.tanaka"), &after);
    let issue_id: Option<u64> = regex::Regex::new(r"\[#(\d+) ").unwrap().captures(&after).and_then(|m| m[1].parse().ok());
    let issue: Value = match issue_id {
        Some(id) => ureq::get(&format!("{REDMINE}/issues/{id}.json")).set("X-Redmine-API-Key", &s.redmine_key).call()?.into_json()?,
        None => Value::Null,
    };
    let i = &issue["issue"];
    println!("  Redmine #{}: {} · author {} · project {}", i["id"], i["subject"].as_str().unwrap_or_default(), i["author"]["name"], i["project"]["name"]);
    c.check("the ticket is in Engineering, written by Kraki's own Redmine user", i["project"]["name"] == "Engineering" && i["author"]["name"].as_str().unwrap_or_default().starts_with("Kraki"), &i.to_string());
    c.check("the ticket says who asked for it", i["description"].as_str().unwrap_or_default().contains("Requested by @noa.tanaka"), &i["description"].to_string());
    // The decision removed the buttons: Mattermost has nothing left to click.
    let second = click(&s.noa, card_id, "approve");
    let again = message_of(&s.noa, card_id);
    c.check("the buttons are gone, so a second click files nothing", second.is_err() && again == after, &format!("{second:?} {again}"));
    Ok(issue_id)
}

fn every_step_audited(c: &mut Checks, s: &Scene, card_id: &str, issue_id: Option<u64>) -> Result<()> {
    let rows = audit_rows(&proposal_id(s, card_id, issue_id)?)?;
    println!("  audit: {rows}");
    c.check(
        "every step is in the audit log",
        rows.contains("proposal_created:noa.tanaka") && rows.contains("proposal_decision_refused:noa.tanaka") && rows.contains("proposal_approved:noa.tanaka") && rows.contains("write_executed:noa.tanaka"),
        &rows,
    );
    Ok(())
}

/// The proposal behind the card: from its button, or (the update removes the buttons) from the
/// audit log.
fn proposal_id(s: &Scene, card_id: &str, issue_id: Option<u64>) -> Result<String> {
    let from_card = get(&s.noa, &format!("/api/v4/posts/{card_id}")).ok().and_then(|p| p["props"]["attachments"][0]["actions"][0]["integration"]["context"]["proposal"].as_str().map(str::to_string));
    if let Some(p) = from_card {
        return Ok(p);
    }
    let pw = env_get("AUDIT_READER_PASSWORD").unwrap_or_default();
    let q = format!("SELECT detail->>'proposal_id' FROM audit.event WHERE event = 'write_executed' AND resource_id = '{}' ORDER BY ts DESC LIMIT 1", issue_id.unwrap_or_default());
    let out = Command::new("docker")
        .args(["exec", "-e", &format!("PGPASSWORD={pw}"), "kraki-postgres-1", "psql", "-h", "localhost", "-U", "audit_reader", "-d", "coworker_audit", "-tAc", &q])
        .env("MSYS_NO_PATHCONV", "1")
        .output()?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn a_rejected_draft(c: &mut Checks, s: &Scene, timeout: Duration) -> Result<()> {
    step("4. A second draft, rejected: nothing filed");
    let (_, card) = ask_for_ticket(&s.noa, &s.channel_id, &s.bot_id, "@kraki file a ticket in Engineering to update the api-gateway on-call contacts page", timeout)?;
    let Some((id, _)) = card else {
        c.check("a second draft card appears", false, "no card");
        return Ok(());
    };
    click(&s.noa, &id, "reject")?;
    std::thread::sleep(Duration::from_secs(2));
    let m = message_of(&s.noa, &id);
    c.check("the card says Not filed, rejected by noa", m.contains("Not filed") && m.contains("rejected by @noa.tanaka"), &m);
    Ok(())
}

fn clean_up(s: &Scene, issue_id: Option<u64>) {
    step("5. Clean up: delete the ticket this test filed");
    if let Some(id) = issue_id {
        let gone = ureq::delete(&format!("{REDMINE}/issues/{id}.json")).set("X-Redmine-API-Key", &s.redmine_key).call().is_ok();
        println!("  #{id} {}", if gone { "deleted" } else { "NOT deleted; remove it by hand" });
    }
}
