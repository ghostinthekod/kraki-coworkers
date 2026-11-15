//! Mattermost: the platform's admin token, the coworkers' bots, `/kraki`, the alerts bot.

use crate::env_get;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use super::ADMIN_PASSWORD;

const MM: &str = "http://localhost:8065";

pub(super) fn mattermost() -> Result<String> {
    let login = ureq::post(&format!("{MM}/api/v4/users/login"))
        .send_json(json!({ "login_id": "admin", "password": ADMIN_PASSWORD }))
        .context("Mattermost login (is the stack up?)")?;
    let session = login.header("Token").context("no session token")?.to_string();
    let me: Value = login.into_json()?;
    let auth = format!("Bearer {session}");
    enable_bots(&auth)?;
    let token: Value = ureq::post(&format!("{MM}/api/v4/users/{}/tokens", me["id"].as_str().unwrap_or_default()))
        .set("Authorization", &auth)
        .send_json(json!({ "description": "coworker-platform (Mattermost MCP server)" }))
        .context("creating the Mattermost token")?
        .into_json()?;
    token["token"].as_str().map(str::to_string).context("Mattermost returned no token")
}

/// The platform's Mattermost admin token from `.env`, as an Authorization header value.
fn admin_auth() -> Result<String> {
    let admin = env_get("MATTERMOST_TOKEN").context("MATTERMOST_TOKEN missing; run the Mattermost step first")?;
    Ok(format!("Bearer {admin}"))
}

/// Changes some of Mattermost's settings.
fn patch_config(auth: &str, settings: Value) -> Result<()> {
    ureq::put(&format!("{MM}/api/v4/config/patch")).set("Authorization", auth).send_json(settings).context("Mattermost config patch")?;
    Ok(())
}

/// Access tokens and bot accounts, which the platform's bots need.
fn enable_bots(auth: &str) -> Result<()> {
    patch_config(auth, json!({ "ServiceSettings": { "EnableUserAccessTokens": true, "EnableBotAccountCreation": true } }))
}

/// Mattermost may call these hosts on the Docker network (slash command, dialogs, buttons).
pub(super) fn allow_internal_hosts(hosts: &[&str]) -> Result<()> {
    allow_hosts(&admin_auth()?, hosts)
}

/// Adds hosts to the ones Mattermost may call, keeping what is already allowed.
fn allow_hosts(auth: &str, hosts: &[&str]) -> Result<()> {
    let config: Value = ureq::get(&format!("{MM}/api/v4/config")).set("Authorization", auth).call()?.into_json()?;
    let mut allowed: Vec<String> = config["ServiceSettings"]["AllowedUntrustedInternalConnections"].as_str().unwrap_or_default().split_whitespace().map(str::to_string).collect();
    for h in hosts {
        if !allowed.iter().any(|a| a == h) {
            allowed.push(h.to_string());
        }
    }
    patch_config(auth, json!({ "ServiceSettings": { "AllowedUntrustedInternalConnections": allowed.join(" ") } }))?;
    println!("  allowed: {}", allowed.join(" "));
    Ok(())
}

/// The private admin channel and the alerts bot in it. Returns (bot token, channel id).
pub(super) fn alerts_bot() -> Result<(String, String)> {
    let auth = admin_auth()?;
    let team: Value = ureq::get(&format!("{MM}/api/v4/teams/name/foo")).set("Authorization", &auth).call()?.into_json()?;
    let team_id = team["id"].as_str().unwrap_or_default();
    let channel: Value = match ureq::get(&format!("{MM}/api/v4/teams/{team_id}/channels/name/platform-alerts")).set("Authorization", &auth).call() {
        Ok(r) => r.into_json()?,
        Err(_) => ureq::post(&format!("{MM}/api/v4/channels"))
            .set("Authorization", &auth)
            .send_json(json!({ "team_id": team_id, "name": "platform-alerts", "display_name": "Platform alerts", "type": "P",
                               "purpose": "Guardrail alerts from the auditor (ADR 0013). Platform admins only: alerts name people." }))
            .context("creating ~platform-alerts")?
            .into_json()?,
    };
    let channel_id = channel["id"].as_str().context("no channel id")?.to_string();
    let token = mattermost_bot(&Bot { coworker: "_alerts", username: "kraki-alerts", display_name: "Kraki alerts", team: "foo", channels: &["platform-alerts"], picture: None })?;
    Ok((token, channel_id))
}

/// `/kraki` in every team, pointing at the setup service (ADR 0004). Returns the commands' tokens,
/// comma-separated: Mattermost sends one with every request, and setup refuses others.
pub(super) fn slash_command() -> Result<String> {
    let auth = admin_auth()?;
    patch_config(&auth, json!({ "ServiceSettings": { "EnableCommands": true } }))?;
    // Mattermost calls the setup service on the internal Docker network (ADR 0003), for the slash
    // command, dialogs and setup-card buttons.
    allow_hosts(&auth, &["setup"])?;
    let teams: Value = ureq::get(&format!("{MM}/api/v4/teams?per_page=200")).set("Authorization", &auth).call()?.into_json()?;
    let mut tokens = Vec::new();
    for team in teams.as_array().into_iter().flatten() {
        tokens.push(kraki_command(&auth, team)?);
        println!("  /kraki is registered in team {}", team["name"].as_str().unwrap_or_default());
    }
    Ok(tokens.join(","))
}

/// The team's `/kraki` command (made if missing); its token.
fn kraki_command(auth: &str, team: &Value) -> Result<String> {
    let team_id = team["id"].as_str().unwrap_or_default();
    let existing: Value = ureq::get(&format!("{MM}/api/v4/commands?team_id={team_id}&custom_only=true")).set("Authorization", auth).call()?.into_json()?;
    let found = existing.as_array().into_iter().flatten().find(|c| c["trigger"] == "kraki" && c["delete_at"].as_i64().unwrap_or(0) == 0);
    if let Some(c) = found {
        return Ok(c["token"].as_str().unwrap_or_default().to_string());
    }
    let made: Value = ureq::post(&format!("{MM}/api/v4/commands"))
        .set("Authorization", auth)
        .send_json(json!({
            "team_id": team_id, "trigger": "kraki", "method": "P", "url": "http://setup:8080/slash",
            "display_name": "Kraki coworkers", "description": "Set up and manage this channel's AI coworkers",
            "auto_complete": true, "auto_complete_desc": "Set up and manage AI coworkers", "auto_complete_hint": "create | list | show | edit | scope | pause | resume | owners | transfer | delete | help"
        }))
        .with_context(|| format!("registering /kraki in team {}", team["name"]))?
        .into_json()?;
    Ok(made["token"].as_str().unwrap_or_default().to_string())
}

/// A coworker's Mattermost bot (phase 3). Keep in step with `bot` in crates/core/src/config/seeds.rs.
pub(super) struct Bot {
    pub(super) coworker: &'static str,
    pub(super) username: &'static str,
    display_name: &'static str,
    team: &'static str,
    channels: &'static [&'static str],
    /// Profile picture, a PNG in the repo (source SVG beside it).
    picture: Option<&'static str>,
}

pub(super) const BOTS: &[Bot] = &[Bot {
    coworker: "eng-api-gateway",
    username: "kraki",
    display_name: "Kraki",
    team: "foo",
    channels: &["team-eng-api-gateway", "eng-all", "incidents"],
    picture: Some("deploy/mattermost/kraki.png"),
}];

/// Uploads a PNG as a user's profile picture (Mattermost 11 has no separate bot icon endpoint).
pub(super) fn set_picture(auth: &str, user_id: &str, path: &str) -> Result<()> {
    let png = std::fs::read(crate::root().join(path)).with_context(|| format!("reading {path}"))?;
    let boundary = format!("----coworker{}", uuid::Uuid::new_v4().simple());
    let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"picture.png\"\r\nContent-Type: image/png\r\n\r\n").into_bytes();
    body.extend_from_slice(&png);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    ureq::post(&format!("{MM}/api/v4/users/{user_id}/image"))
        .set("Authorization", auth)
        .set("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
        .send_bytes(&body)?;
    Ok(())
}

/// `.env` key of a coworker's bot token, read by the connector: BOT_TOKEN_ENG_API_GATEWAY.
pub(super) fn bot_token_key(coworker: &str) -> String {
    format!("BOT_TOKEN_{}", coworker.to_uppercase().replace('-', "_"))
}

/// Creates (or finds) the bot, adds it to its team and channels, and returns a new access token.
/// Uses the platform's Mattermost admin token from `.env`.
pub(super) fn mattermost_bot(bot: &Bot) -> Result<String> {
    let auth = admin_auth()?;
    // Also set by the Mattermost step; repeated so this step stands alone.
    enable_bots(&auth)?;
    let user_id = find_or_create_bot(&auth, bot)?;
    join_team_and_channels(&auth, bot, &user_id)?;
    if let Some(picture) = bot.picture {
        set_picture(&auth, &user_id, picture).with_context(|| format!("setting @{}'s picture", bot.username))?;
        println!("  @{} has its picture ({picture})", bot.username);
    }
    let token: Value = post(&auth, &format!("/api/v4/users/{user_id}/tokens"), json!({ "description": "coworker connector" }))
        .context("creating the bot's access token")?
        .into_json()?;
    token["token"].as_str().map(str::to_string).context("Mattermost returned no bot token")
}

fn get(auth: &str, path: &str) -> Result<Value> {
    Ok(ureq::get(&format!("{MM}{path}")).set("Authorization", auth).call().with_context(|| format!("GET {path}"))?.into_json()?)
}

fn post(auth: &str, path: &str, body: Value) -> Result<ureq::Response, Box<ureq::Error>> {
    ureq::post(&format!("{MM}{path}")).set("Authorization", auth).send_json(body).map_err(Box::new)
}

/// The bot's user id: a new bot, or the existing one on a second bootstrap.
fn find_or_create_bot(auth: &str, bot: &Bot) -> Result<String> {
    let user_id = match post(auth, "/api/v4/bots", json!({ "username": bot.username, "display_name": bot.display_name, "description": format!("AI coworker {}", bot.coworker) })) {
        Ok(r) => r.into_json::<Value>()?["user_id"].as_str().unwrap_or_default().to_string(),
        Err(_) => get(auth, &format!("/api/v4/users/username/{}", bot.username))?["id"].as_str().unwrap_or_default().to_string(),
    };
    if user_id.is_empty() {
        bail!("couldn't create or find bot @{}", bot.username);
    }
    Ok(user_id)
}

/// The bot joins its team and channels. Joining twice is harmless: Mattermost returns the
/// existing membership.
fn join_team_and_channels(auth: &str, bot: &Bot, user_id: &str) -> Result<()> {
    let team_id = get(auth, &format!("/api/v4/teams/name/{}", bot.team))?["id"].as_str().unwrap_or_default().to_string();
    let _ = post(auth, &format!("/api/v4/teams/{team_id}/members"), json!({ "team_id": team_id, "user_id": user_id }));
    for ch in bot.channels {
        let cid = get(auth, &format!("/api/v4/teams/{team_id}/channels/name/{ch}"))?["id"].as_str().unwrap_or_default().to_string();
        post(auth, &format!("/api/v4/channels/{cid}/members"), json!({ "user_id": user_id })).with_context(|| format!("adding @{} to ~{ch}", bot.username))?;
        println!("  @{} is in ~{ch}", bot.username);
    }
    Ok(())
}
