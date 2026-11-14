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
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::process::Command;
use std::time::{Duration, Instant};

const REDMINE: &str = "http://localhost:3080";
const CHANNEL: &str = "team-eng-api-gateway";
const ASKER: &str = "noa.tanaka";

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

pub fn run(timeout: Duration) -> Result<bool> {
    let mut c = Checks(0, Vec::new());
    let (noa, _) = login(ASKER)?;
    let admin = env_get("MATTERMOST_TOKEN").context("MATTERMOST_TOKEN missing")?;
    let redmine_key = env_get("REDMINE_API_KEY").context("REDMINE_API_KEY missing")?;
    let bot_id = get(&noa, "/api/v4/users/username/kraki")?["id"].as_str().unwrap_or_default().to_string();
    let channel_id = get(&noa, &format!("/api/v4/teams/name/foo/channels/name/{CHANNEL}"))?["id"].as_str().unwrap_or_default().to_string();

    step("1. noa asks @kraki to file a ticket: a draft card, nothing filed yet");
    let (_, card) = ask_for_ticket(&noa, &channel_id, &bot_id, "@kraki please file a ticket in Engineering to write a credential rotation runbook for api-gateway", timeout)?;
    let Some((card_id, card_text)) = card else {
        c.check("a draft card appears in the thread", false, "no card");
        println!("\nsmoke-writes: {}/{} checks passed", c.0, c.0 + c.1.len() as u32);
        return Ok(false);
    };
    c.check("a draft card appears, which only noa can approve", card_text.contains("only @noa.tanaka can approve"), &card_text);

    step("2. Someone else clicks Approve: refused");
    click(&admin, &card_id, "approve")?;
    std::thread::sleep(Duration::from_secs(2));
    let after = message_of(&noa, &card_id);
    c.check("the card is unchanged after admin's click", after.contains("Draft ticket"), &after);

    step("3. noa clicks Approve: filed as Kraki, with who asked");
    click(&noa, &card_id, "approve")?;
    std::thread::sleep(Duration::from_secs(3));
    let after = message_of(&noa, &card_id);
    c.check("the card now says Filed, approved by noa", after.contains("Filed") && after.contains("approved by @noa.tanaka"), &after);
    let issue_id: Option<u64> = regex::Regex::new(r"\[#(\d+) ").unwrap().captures(&after).and_then(|m| m[1].parse().ok());
    let issue: Value = match issue_id {
        Some(id) => ureq::get(&format!("{REDMINE}/issues/{id}.json")).set("X-Redmine-API-Key", &redmine_key).call()?.into_json()?,
        None => Value::Null,
    };
    let i = &issue["issue"];
    println!("  Redmine #{}: {} · author {} · project {}", i["id"], i["subject"].as_str().unwrap_or_default(), i["author"]["name"], i["project"]["name"]);
    c.check("the ticket is in Engineering, written by Kraki's own Redmine user", i["project"]["name"] == "Engineering" && i["author"]["name"].as_str().unwrap_or_default().starts_with("Kraki"), &i.to_string());
    c.check("the ticket says who asked for it", i["description"].as_str().unwrap_or_default().contains("Requested by @noa.tanaka"), &i["description"].to_string());
    // The decision removed the buttons: Mattermost has nothing left to click.
    let second = click(&noa, &card_id, "approve");
    let again = message_of(&noa, &card_id);
    c.check("the buttons are gone, so a second click files nothing", second.is_err() && again == after, &format!("{second:?} {again}"));

    let proposal = get(&noa, &format!("/api/v4/posts/{card_id}")).ok().and_then(|p| p["props"]["attachments"][0]["actions"][0]["integration"]["context"]["proposal"].as_str().map(str::to_string));
    // The update removes the buttons; read the proposal id from the audit log instead.
    let proposal = match proposal {
        Some(p) => p,
        None => {
            let pw = env_get("AUDIT_READER_PASSWORD").unwrap_or_default();
            let q = format!("SELECT detail->>'proposal_id' FROM audit.event WHERE event = 'write_executed' AND resource_id = '{}' ORDER BY ts DESC LIMIT 1", issue_id.unwrap_or_default());
            let out = Command::new("docker")
                .args(["exec", "-e", &format!("PGPASSWORD={pw}"), "kraki-postgres-1", "psql", "-h", "localhost", "-U", "audit_reader", "-d", "coworker_audit", "-tAc", &q])
                .env("MSYS_NO_PATHCONV", "1")
                .output()?;
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }
    };
    let rows = audit_rows(&proposal)?;
    println!("  audit: {rows}");
    c.check(
        "every step is in the audit log",
        rows.contains("proposal_created:noa.tanaka") && rows.contains("proposal_decision_refused:noa.tanaka") && rows.contains("proposal_approved:noa.tanaka") && rows.contains("write_executed:noa.tanaka"),
        &rows,
    );

    step("4. A second draft, rejected: nothing filed");
    let (_, card2) = ask_for_ticket(&noa, &channel_id, &bot_id, "@kraki file a ticket in Engineering to update the api-gateway on-call contacts page", timeout)?;
    match card2 {
        Some((id2, _)) => {
            click(&noa, &id2, "reject")?;
            std::thread::sleep(Duration::from_secs(2));
            let m = message_of(&noa, &id2);
            c.check("the card says Not filed, rejected by noa", m.contains("Not filed") && m.contains("rejected by @noa.tanaka"), &m);
        }
        None => c.check("a second draft card appears", false, "no card"),
    }

    step("5. Clean up: delete the ticket this test filed");
    if let Some(id) = issue_id {
        let gone = ureq::delete(&format!("{REDMINE}/issues/{id}.json")).set("X-Redmine-API-Key", &redmine_key).call().is_ok();
        println!("  #{id} {}", if gone { "deleted" } else { "NOT deleted; remove it by hand" });
    }

    println!("\nsmoke-writes: {}/{} checks passed{}", c.0, c.0 + c.1.len() as u32, if c.1.is_empty() { String::new() } else { format!("; failed: {}", c.1.join("; ")) });
    Ok(c.1.is_empty())
}
