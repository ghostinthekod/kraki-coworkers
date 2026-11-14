//! `/kraki` (ADR 0002, 0004): the slash command, its dialogs and the setup card's buttons.
//!
//! Who may do what (checked live in Mattermost on every request, never cached):
//!   create                      a channel admin of the channel (or a system admin)
//!   edit, scope, pause, resume  the owner, a co-owner, a channel admin of the home channel, a system admin
//!   owners, transfer, delete    the same, except co-owners
//!   show, history, list, help   anyone
//!
//! Every change is a new config version (ADR 0007), checked when saved, and the coworker posts a
//! one-line note in its home channel.

use crate::App;
use crate::mm::User;
use crate::signed;
use coworker_core::config::{self, Change, CoworkerConfig, Scope, Status};
use coworker_core::config_store::{self, SaveError};
use coworker_core::offlimits;
use serde_json::{Value, json};
use std::collections::HashMap;

/// Mattermost limits a dialog textarea to 3,000 characters; the store accepts up to 4,000
/// (the web console, ADR 0004, will allow the rest).
const DIALOG_TEXT_MAX: usize = 3000;
/// Soft cap per home channel (ADR 0002).
const MAX_PER_CHANNEL: usize = 3;

pub fn ephemeral(text: impl Into<String>) -> Value {
    json!({ "response_type": "ephemeral", "text": text.into() })
}

const HELP: &str = "**/kraki** sets up and manages this channel's AI coworkers.
| Command | What it does | Who |
|---|---|---|
| `/kraki create` | Create a coworker for this channel | channel admins |
| `/kraki list` | Coworkers in this channel, and the ones you own | anyone |
| `/kraki show [name]` | Its settings and current version | anyone |
| `/kraki history [name]` | Every saved version | anyone |
| `/kraki edit [name]` | Name, description, team instructions | owner, co-owners |
| `/kraki scope [name]` | What it may read: wiki, code, Redmine projects, channels | owner, co-owners |
| `/kraki pause [name]` / `resume [name]` | Stop or restart answering | owner, co-owners |
| `/kraki owners [name] @a @b` | Name up to 3 co-owners (none: clear them) | owner |
| `/kraki transfer [name] @user` | Hand ownership to another member of the home channel | owner |
| `/kraki delete [name] confirm` | Remove it for good | owner |

`[name]` is optional in the coworker's home channel when it has only one coworker.";

/// Who is acting, and where.
struct Ctx {
    team_id: String,
    channel_id: String,
    channel_name: String,
    user: User,
    trigger_id: String,
}

fn now_ms() -> i64 {
    coworker_core::queue::now_ms()
}

/// `POST /slash`: Mattermost's slash-command request (form fields).
pub async fn slash(app: &App, form: &HashMap<String, String>) -> Value {
    let f = |k: &str| form.get(k).cloned().unwrap_or_default();
    if !app.slash_tokens.iter().any(|t| t == &f("token")) {
        tracing::warn!("slash command with an unknown token");
        return ephemeral("This command isn't set up correctly (unknown token). Ask a platform admin to run `cargo xtask bootstrap`.");
    }
    let user = match app.mm.user(&f("user_id")).await {
        Ok(u) => u,
        Err(e) => return ephemeral(format!("I couldn't look you up in Mattermost: {e}")),
    };
    let ctx = Ctx { team_id: f("team_id"), channel_id: f("channel_id"), channel_name: f("channel_name"), user, trigger_id: f("trigger_id") };
    let text = f("text");
    let mut words = text.split_whitespace();
    let sub = words.next().unwrap_or("help").to_lowercase();
    let args: Vec<String> = words.map(str::to_string).collect();
    tracing::info!(command = %sub, user = %ctx.user.username, channel = %ctx.channel_name, "/kraki");
    let result = match sub.as_str() {
        "create" => create(app, &ctx).await,
        "list" => list(app, &ctx).await,
        "show" => show(app, &ctx, &args).await,
        "history" => history(app, &ctx, &args).await,
        "edit" => open_edit(app, &ctx, &args).await,
        "scope" => open_scope(app, &ctx, &args).await,
        "pause" => set_status(app, &ctx, &args, Status::Paused).await,
        "resume" => set_status(app, &ctx, &args, Status::Active).await,
        "owners" => owners(app, &ctx, &args).await,
        "transfer" => transfer(app, &ctx, &args).await,
        "delete" => delete(app, &ctx, &args).await,
        _ => Ok(ephemeral(HELP)),
    };
    result.unwrap_or_else(|e| ephemeral(format!("Something went wrong: {e}")))
}

/// The coworker a command is about: named (id or @bot), or the only one living in this channel.
async fn resolve(app: &App, ctx: &Ctx, args: &[String]) -> Result<CoworkerConfig, String> {
    let all: Vec<CoworkerConfig> = app.configs.list().await.map_err(|e| e.to_string())?.into_iter().filter(|c| c.status != Status::Deleted).collect();
    if let Some(name) = args.iter().find(|a| !a.starts_with('@') && a.as_str() != "confirm") {
        let name = name.trim_start_matches('@').to_lowercase();
        return all
            .into_iter()
            .find(|c| c.id == name || c.bot.as_deref() == Some(name.as_str()))
            .ok_or_else(|| format!("There's no coworker called `{name}`. `/kraki list` shows the ones here."));
    }
    let here: Vec<CoworkerConfig> = all.into_iter().filter(|c| c.home_channel == ctx.channel_name).collect();
    match here.len() {
        1 => Ok(here.into_iter().next().unwrap()),
        0 => Err(format!("No coworker lives in ~{}. Name one, e.g. `/kraki show kraki`.", ctx.channel_name)),
        _ => Err(format!("~{} has several coworkers ({}). Name one.", ctx.channel_name, here.iter().map(|c| format!("`{}`", c.id)).collect::<Vec<_>>().join(", "))),
    }
}

/// The home channel's id, looked up in the caller's team first, then in every team.
async fn home_id(app: &App, cfg: &CoworkerConfig, team_id: &str) -> anyhow::Result<String> {
    if let Some((id, _, _)) = app.mm.channel_by_name(team_id, &cfg.home_channel).await? {
        return Ok(id);
    }
    for t in app.mm.get("/api/v4/teams?per_page=200").await?.as_array().cloned().unwrap_or_default() {
        if let Some((id, _, _)) = app.mm.channel_by_name(t["id"].as_str().unwrap_or_default(), &cfg.home_channel).await? {
            return Ok(id);
        }
    }
    anyhow::bail!("the home channel ~{} doesn't exist", cfg.home_channel)
}

/// Owner, system admin, or a channel admin of the home channel (ADR 0002: also takes over a
/// coworker whose owner left or lost admin).
async fn can_manage(app: &App, cfg: &CoworkerConfig, user: &User, team_id: &str) -> anyhow::Result<bool> {
    if user.system_admin || cfg.owner.as_deref() == Some(user.username.as_str()) {
        return Ok(true);
    }
    app.mm.is_channel_admin(&home_id(app, cfg, team_id).await?, &user.id).await
}

/// Managers and co-owners (ADR 0004).
async fn can_edit(app: &App, cfg: &CoworkerConfig, user: &User, team_id: &str) -> anyhow::Result<bool> {
    Ok(cfg.co_owners.iter().any(|c| c == &user.username) || can_manage(app, cfg, user, team_id).await?)
}

fn who_may(cfg: &CoworkerConfig, co_owners: bool) -> String {
    let mut who = vec![cfg.owner.as_deref().map(|o| format!("its owner @{o}")).unwrap_or_else(|| "its owner".into())];
    if co_owners && !cfg.co_owners.is_empty() {
        who.push("its co-owners".into());
    }
    who.push(format!("a channel admin of ~{}", cfg.home_channel));
    who.join(", ")
}

/// Saves a changed copy as a new version and posts the change note. `change` is the note text.
async fn save(app: &App, start: &CoworkerConfig, mut new: CoworkerConfig, by: &User, team_id: &str, change: &str) -> Result<CoworkerConfig, SaveError> {
    new.change = Change { by: by.username.clone(), at_ms: now_ms(), note: change.to_string() };
    let saved = app.configs.save(new, Some(start.config_version)).await?;
    audit_change(&saved).await;
    note(app, &saved, team_id).await;
    Ok(saved)
}

/// `config_changed` (ADR 0013): who changed which coworker, to which version and state.
async fn audit_change(cfg: &CoworkerConfig) {
    let mut ev = coworker_core::audit::AuditEvent::new("setup", "config_changed");
    ev.requester = Some(cfg.change.by.clone());
    ev.coworker = Some(cfg.id.clone());
    ev.config_version = Some(cfg.config_version as i32);
    ev.audience = Some(cfg.home_channel.clone());
    ev.outcome = Some(cfg.status.as_str().into());
    ev.reason = Some(cfg.change.note.clone());
    ev.detail = json!({ "template": cfg.template, "scope": cfg.scope, "owner": cfg.owner, "co_owners": cfg.co_owners });
    coworker_core::audit::publish_logged(ev).await;
}

/// The one-line change note in the home channel (ADR 0004), posted by the coworker itself.
async fn note(app: &App, cfg: &CoworkerConfig, team_id: &str) {
    let Some(token) = config_store::bot_token(&app.js, &cfg.id).await else { return };
    let Ok(channel) = home_id(app, cfg, team_id).await else { return };
    let text = format!("_{} · version {} · @{}: {}_", cfg.display_name, cfg.config_version, cfg.change.by, cfg.change.note);
    if let Err(e) = app.mm.post_as(&token, &channel, &text, None).await {
        tracing::warn!(coworker = %cfg.id, error = %e, "couldn't post the change note");
    }
}

fn save_error(e: SaveError) -> Value {
    match e {
        SaveError::Conflict { current } => ephemeral(format!("Someone saved version {current} in the meantime. Run the command again to start from it.")),
        SaveError::Invalid(why) => ephemeral(format!("Not saved:\n- {}", why.join("\n- "))),
        SaveError::Store(e) => ephemeral(format!("Not saved: {e}")),
    }
}

fn scope_line(s: &Scope, home: &str) -> String {
    let mut parts = Vec::new();
    if s.bookstack {
        parts.push("wiki".to_string());
    }
    if s.gitea {
        parts.push("code (Gitea)".to_string());
    }
    if !s.redmine_projects.is_empty() {
        parts.push(format!("Redmine: {}", s.redmine_projects.join(", ")));
    }
    if s.propose_tickets && !s.redmine_projects.is_empty() {
        parts.push("drafts Redmine tickets for approval".to_string());
    }
    let others: Vec<String> = s.mattermost_channels.iter().filter(|c| c.as_str() != home).map(|c| format!("~{c}")).collect();
    parts.push(format!("channels: ~{home}{}", if others.is_empty() { String::new() } else { format!(", {}", others.join(", ")) }));
    parts.join(" · ")
}

fn summary(cfg: &CoworkerConfig) -> String {
    let t = cfg.template();
    let co = if cfg.co_owners.is_empty() { "none".to_string() } else { cfg.co_owners.iter().map(|c| format!("@{c}")).collect::<Vec<_>>().join(", ") };
    format!(
        "**{}** ({}) · `{}` · version {} · **{}**\n{}\n- Owner: {} · co-owners: {co}\n- Home channel: ~{} · template: {}\n- Reads: {}\n- Last change: @{}: {}\n- Team instructions ({} characters):\n> {}",
        cfg.display_name,
        cfg.bot.as_deref().map(|b| format!("@{b}")).unwrap_or_else(|| "no bot; evals only".into()),
        cfg.id,
        cfg.config_version,
        cfg.status.as_str(),
        cfg.description,
        cfg.owner.as_deref().map(|o| format!("@{o}")).unwrap_or_else(|| format!("none yet (a channel admin of ~{} can take it over)", cfg.home_channel)),
        cfg.home_channel,
        t.name,
        scope_line(&cfg.scope, &cfg.home_channel),
        cfg.change.by,
        cfg.change.note,
        cfg.team_instructions.chars().count(),
        cfg.team_instructions.replace('\n', "\n> ")
    )
}

// ---- read-only commands ------------------------------------------------------------------------

async fn list(app: &App, ctx: &Ctx) -> anyhow::Result<Value> {
    let all: Vec<CoworkerConfig> = app.configs.list().await?.into_iter().filter(|c| c.status != Status::Deleted).collect();
    let line = |c: &CoworkerConfig| format!("- **{}** `{}` {} · ~{} · {} · v{}", c.display_name, c.id, c.bot.as_deref().map(|b| format!("@{b}")).unwrap_or_default(), c.home_channel, c.status.as_str(), c.config_version);
    let here: Vec<String> = all.iter().filter(|c| c.home_channel == ctx.channel_name).map(line).collect();
    let mine: Vec<String> = all.iter().filter(|c| c.home_channel != ctx.channel_name && c.can_edit(&ctx.user.username)).map(line).collect();
    let mut text = if here.is_empty() { format!("No coworker lives in ~{} yet. A channel admin can add one with `/kraki create`.", ctx.channel_name) } else { format!("Coworkers in ~{}:\n{}", ctx.channel_name, here.join("\n")) };
    if !mine.is_empty() {
        text.push_str(&format!("\n\nYou also own or co-own:\n{}", mine.join("\n")));
    }
    Ok(ephemeral(text))
}

async fn show(app: &App, ctx: &Ctx, args: &[String]) -> anyhow::Result<Value> {
    Ok(match resolve(app, ctx, args).await {
        Ok(cfg) => ephemeral(summary(&cfg)),
        Err(e) => ephemeral(e),
    })
}

async fn history(app: &App, ctx: &Ctx, args: &[String]) -> anyhow::Result<Value> {
    let cfg = match resolve(app, ctx, args).await {
        Ok(c) => c,
        Err(e) => return Ok(ephemeral(e)),
    };
    let mut lines = vec![format!("Versions of **{}** (`{}`), newest first:", cfg.display_name, cfg.id)];
    for v in app.configs.history(&cfg.id).await?.iter().rev().take(25) {
        lines.push(format!("- **v{}** · {} · @{}: {}", v.config_version, v.status.as_str(), v.change.by, v.change.note));
    }
    lines.push(format!("\nRun the eval suite against one: `cargo xtask eval --config {}@<version>`", cfg.id));
    Ok(ephemeral(lines.join("\n")))
}

// ---- create ------------------------------------------------------------------------------------

async fn create(app: &App, ctx: &Ctx) -> anyhow::Result<Value> {
    let channel = app.mm.get(&format!("/api/v4/channels/{}", ctx.channel_id)).await?;
    if !matches!(channel["type"].as_str(), Some("O") | Some("P")) {
        return Ok(ephemeral("Run `/kraki create` in the team channel the coworker should belong to, not in a direct message."));
    }
    if offlimits::mattermost_channel(&ctx.channel_name) {
        return Ok(ephemeral(offlimits::refusal("The channel", &format!("~{}", ctx.channel_name))));
    }
    if !(ctx.user.system_admin || app.mm.is_channel_admin(&ctx.channel_id, &ctx.user.id).await?) {
        return Ok(ephemeral(format!("Only a channel admin of ~{} can create a coworker here. Ask them, or use `/kraki list` to see the ones you can use.", ctx.channel_name)));
    }
    let here = app.configs.list().await?.into_iter().filter(|c| c.home_channel == ctx.channel_name && c.status != Status::Deleted).count();
    if here >= MAX_PER_CHANNEL {
        return Ok(ephemeral(format!("~{} already has {here} coworkers, the most a channel can have. Delete one first.", ctx.channel_name)));
    }
    let state = signed::sign(&app.key, json!({ "a": "create", "u": ctx.user.id, "team": ctx.team_id, "cid": ctx.channel_id, "ch": ctx.channel_name }), signed::DIALOG_SECS);
    let display = channel["display_name"].as_str().unwrap_or(&ctx.channel_name).to_string();
    let templates: Vec<Value> = config::TEMPLATES.iter().map(|t| json!({ "text": t.name, "value": t.id })).collect();
    let dialog = json!({
        "callback_id": "create",
        "title": "New coworker",
        "introduction_text": format!("A coworker for **{display}**. You'll be its owner. It answers when someone @mentions it here (or DMs it), and it reads Foo's systems **as the person asking**, so nobody sees more through it than they could open themselves. After this you choose what it may read."),
        "submit_label": "Create",
        "state": state,
        "elements": [
            { "display_name": "Template", "name": "template", "type": "select", "options": templates, "default": "generic", "help_text": "The kind of work it does. The platform maintains the template's instructions." },
            { "display_name": "Name", "name": "display_name", "type": "text", "max_length": 64, "placeholder": "Kraki" },
            { "display_name": "Mention name", "name": "username", "type": "text", "min_length": 3, "max_length": 22, "placeholder": "kraki", "help_text": "What people type after @. Lowercase letters, digits, dots and dashes." },
            { "display_name": "What it does", "name": "description", "type": "text", "max_length": 120, "optional": true, "placeholder": "Answers ownership and runbook questions for our team" },
            { "display_name": "Team instructions", "name": "instructions", "type": "textarea", "max_length": DIALOG_TEXT_MAX, "optional": true,
              "default": format!("We are the {display} team. Answer in English, briefly."),
              "help_text": "What your team does and how to answer. The platform's own rules always come first; access is never decided here." }
        ]
    });
    app.mm.open_dialog(&ctx.trigger_id, &format!("{}/dialog", app.url), dialog).await?;
    Ok(json!({}))
}

fn valid_username(u: &str) -> bool {
    let mut chars = u.chars();
    (3..=22).contains(&u.len()) && chars.next().is_some_and(|c| c.is_ascii_lowercase()) && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || ".-_".contains(c))
}

/// Field-level errors for the dialog, or one general error.
fn field_errors(why: &[String]) -> Value {
    let mut fields = serde_json::Map::new();
    let mut general = Vec::new();
    for w in why {
        if w.starts_with("The instructions") {
            fields.insert("instructions".into(), json!(w));
        } else if w.starts_with("The name") {
            fields.insert("display_name".into(), json!(w));
        } else {
            general.push(w.clone());
        }
    }
    if fields.is_empty() { json!({ "error": general.join(" ") }) } else { json!({ "errors": fields }) }
}

async fn submit_create(app: &App, st: &Value, user: &User, sub: &Value) -> anyhow::Result<Value> {
    let (team_id, channel_id, channel_name) = (st["team"].as_str().unwrap_or_default(), st["cid"].as_str().unwrap_or_default(), st["ch"].as_str().unwrap_or_default());
    // Checked again on submit: admin status may have changed while the dialog was open.
    if !(user.system_admin || app.mm.is_channel_admin(channel_id, &user.id).await?) {
        return Ok(json!({ "error": format!("You're no longer a channel admin of ~{channel_name}.") }));
    }
    let text = |k: &str| sub[k].as_str().unwrap_or_default().trim().to_string();
    let username = text("username").trim_start_matches('@').to_lowercase();
    if !valid_username(&username) {
        return Ok(json!({ "errors": { "username": "3–22 characters: lowercase letters, digits, dots and dashes, starting with a letter." } }));
    }
    let id = username.replace(['.', '_'], "-");
    if app.configs.current(&id).await?.is_some() || app.mm.user_by_name(&username).await?.is_some() {
        return Ok(json!({ "errors": { "username": format!("@{username} is already taken. Pick another name.") } }));
    }
    let template = config::template(&text("template")).unwrap_or(config::TEMPLATES[0]);
    let access = app.systems.of(&app.mm, user, team_id).await;
    let mut cfg = CoworkerConfig {
        id: id.clone(),
        config_version: 0,
        display_name: text("display_name"),
        description: if text("description").is_empty() { format!("AI coworker of ~{channel_name}") } else { text("description") },
        home_channel: channel_name.to_string(),
        template: template.id.to_string(),
        team_instructions: text("instructions"),
        // A first scope the owner can access: wiki, their home channel, code if the template
        // needs it and they have a Gitea account. Redmine projects and other channels: /kraki scope.
        scope: Scope { gitea: template.gitea && access.gitea, bookstack: true, redmine_projects: Vec::new(), mattermost_channels: vec![channel_name.to_string()], propose_tickets: false },
        limits: config::DEFAULT_LIMITS,
        model: config::DEFAULT_MODEL,
        freshness_threshold_days: 365,
        bot: Some(username.clone()),
        owner: Some(user.username.clone()),
        co_owners: Vec::new(),
        status: Status::Active,
        change: Change { by: user.username.clone(), at_ms: now_ms(), note: "created".into() },
    };
    if let Err(why) = config::check(&cfg) {
        return Ok(field_errors(&why));
    }
    // The bot, its team and home channel, its token (only the connector and setup hold it).
    let bot_id = app.mm.create_bot(&username, &cfg.display_name, &cfg.description).await?;
    let made = async {
        app.mm.add_to_team(team_id, &bot_id).await?;
        app.mm.add_to_channel(channel_id, &bot_id).await?;
        let token = app.mm.create_token(&bot_id).await?;
        config_store::put_bot_token(&app.js, &id, &token).await?;
        anyhow::Ok(token)
    }
    .await;
    let token = match made {
        Ok(t) => t,
        Err(e) => {
            let _ = app.mm.retire_bot(&bot_id).await;
            return Ok(json!({ "error": format!("Couldn't set up the bot: {e}") }));
        }
    };
    cfg = match app.configs.save(cfg, None).await {
        Ok(c) => {
            audit_change(&c).await;
            c
        }
        Err(e) => {
            let _ = app.mm.retire_bot(&bot_id).await;
            return Ok(json!({ "error": e.to_string() }));
        }
    };
    tracing::info!(coworker = %cfg.id, owner = %user.username, home = %channel_name, "coworker created");
    // The setup card (ADR 0004), posted by the new coworker in its home channel.
    let card = format!(
        "#### :wave: Hi, I'm {} (@{username})\n{}\n\nAsk me by mentioning **@{username}** here, or in a direct message. I look things up **as the person asking**, so I never show anyone more than they could open themselves.\n\n- Owner: @{} · template: {} · version {}\n- I can read: {}",
        cfg.display_name,
        cfg.description,
        user.username,
        template.name,
        cfg.config_version,
        scope_line(&cfg.scope, channel_name)
    );
    let action = |name: &str, act: &str, style: &str| {
        json!({ "id": act.replace('-', ""), "name": name, "style": style, "integration": { "url": format!("{}/action", app.url), "context": { "s": signed::sign(&app.key, json!({ "act": act, "id": cfg.id }), 0) } } })
    };
    let props = json!({ "attachments": [{ "text": "Set me up:", "actions": [action("Edit instructions", "edit", "primary"), action("Choose what I read", "scope", "default"), action("Pause", "pause", "danger")] }] });
    if let Err(e) = app.mm.post_as(&token, channel_id, &card, Some(props)).await {
        tracing::warn!(coworker = %cfg.id, error = %e, "couldn't post the setup card");
    }
    Ok(json!({}))
}

// ---- edit --------------------------------------------------------------------------------------

async fn open_edit(app: &App, ctx: &Ctx, args: &[String]) -> anyhow::Result<Value> {
    let cfg = match resolve(app, ctx, args).await {
        Ok(c) => c,
        Err(e) => return Ok(ephemeral(e)),
    };
    edit_dialog(app, &cfg, &ctx.user, &ctx.team_id, &ctx.trigger_id).await
}

async fn edit_dialog(app: &App, cfg: &CoworkerConfig, user: &User, team_id: &str, trigger_id: &str) -> anyhow::Result<Value> {
    if !can_edit(app, cfg, user, team_id).await? {
        return Ok(ephemeral(format!("Only {} can change {}.", who_may(cfg, true), cfg.display_name)));
    }
    let long = cfg.team_instructions.chars().count() > DIALOG_TEXT_MAX;
    let state = signed::sign(&app.key, json!({ "a": "edit", "u": user.id, "id": cfg.id, "v": cfg.config_version, "team": team_id }), signed::DIALOG_SECS);
    let mut elements = vec![
        json!({ "display_name": "Name", "name": "display_name", "type": "text", "max_length": 64, "default": cfg.display_name }),
        json!({ "display_name": "What it does", "name": "description", "type": "text", "max_length": 120, "optional": true, "default": cfg.description }),
    ];
    if !long {
        elements.push(json!({ "display_name": "Team instructions", "name": "instructions", "type": "textarea", "max_length": DIALOG_TEXT_MAX, "optional": true, "default": cfg.team_instructions,
            "help_text": "What your team does and how to answer. Checked when you save: no secrets, nothing that tries to override the platform's rules." }));
    }
    elements.push(json!({ "display_name": "What changed (for the note in the channel)", "name": "note", "type": "text", "max_length": 120, "optional": true, "placeholder": "e.g. answer in German" }));
    let dialog = json!({
        "callback_id": "edit",
        "title": format!("Edit {}", cfg.display_name),
        "introduction_text": format!("Version {} · saving creates version {}.{}", cfg.config_version, cfg.config_version + 1, if long { " The team instructions are longer than a dialog allows; they stay as they are." } else { "" }),
        "submit_label": "Save",
        "state": state,
        "elements": elements,
    });
    app.mm.open_dialog(trigger_id, &format!("{}/dialog", app.url), dialog).await?;
    Ok(json!({}))
}

async fn submit_edit(app: &App, st: &Value, user: &User, sub: &Value) -> anyhow::Result<Value> {
    let team_id = st["team"].as_str().unwrap_or_default();
    let Some(cur) = app.configs.current(st["id"].as_str().unwrap_or_default()).await? else { return Ok(json!({ "error": "That coworker no longer exists." })) };
    if !can_edit(app, &cur, user, team_id).await? {
        return Ok(json!({ "error": format!("Only {} can change {}.", who_may(&cur, true), cur.display_name) }));
    }
    if Some(cur.config_version as u64) != st["v"].as_u64() {
        return Ok(json!({ "error": format!("Someone saved version {} while you were editing. Close this and run /kraki edit again.", cur.config_version) }));
    }
    let text = |k: &str| sub[k].as_str().unwrap_or_default().trim().to_string();
    let mut new = cur.clone();
    new.display_name = text("display_name");
    new.description = text("description");
    if sub.get("instructions").is_some() {
        new.team_instructions = text("instructions");
    }
    let mut what = Vec::new();
    if new.display_name != cur.display_name {
        what.push(format!("name is now {}", new.display_name));
    }
    if new.description != cur.description {
        what.push("description changed".to_string());
    }
    if new.team_instructions != cur.team_instructions {
        what.push("team instructions changed".to_string());
    }
    if what.is_empty() {
        return Ok(json!({}));
    }
    if let Err(why) = config::check(&new) {
        return Ok(field_errors(&why));
    }
    let note_text = if text("note").is_empty() { what.join(", ") } else { format!("{} ({})", what.join(", "), text("note")) };
    match save(app, &cur, new, user, team_id, &note_text).await {
        Ok(saved) => {
            if saved.display_name != cur.display_name || saved.description != cur.description {
                if let Some(b) = &saved.bot {
                    if let Ok(Some(bot)) = app.mm.user_by_name(b).await {
                        let _ = app.mm.update_bot(&bot.id, &saved.display_name, &saved.description).await;
                    }
                }
            }
            Ok(json!({}))
        }
        Err(SaveError::Invalid(why)) => Ok(field_errors(&why)),
        Err(e) => Ok(json!({ "error": e.to_string() })),
    }
}

// ---- scope -------------------------------------------------------------------------------------

async fn open_scope(app: &App, ctx: &Ctx, args: &[String]) -> anyhow::Result<Value> {
    let cfg = match resolve(app, ctx, args).await {
        Ok(c) => c,
        Err(e) => return Ok(ephemeral(e)),
    };
    scope_dialog(app, &cfg, &ctx.user, &ctx.team_id, &ctx.trigger_id).await
}

/// Options: what the editor can access, plus what is already in scope (kept, even when the
/// editor couldn't add it themselves).
async fn scope_dialog(app: &App, cfg: &CoworkerConfig, user: &User, team_id: &str, trigger_id: &str) -> anyhow::Result<Value> {
    if !can_edit(app, cfg, user, team_id).await? {
        return Ok(ephemeral(format!("Only {} can change what {} reads.", who_may(cfg, true), cfg.display_name)));
    }
    let access = app.systems.of(&app.mm, user, team_id).await;
    let mut projects = access.redmine_projects.clone();
    for p in &cfg.scope.redmine_projects {
        if !projects.iter().any(|(id, _)| id == p) {
            projects.push((p.clone(), p.clone()));
        }
    }
    let mut channels: Vec<(String, String)> = access.channels.iter().filter(|(n, _)| n != &cfg.home_channel).cloned().collect();
    for c in cfg.scope.mattermost_channels.iter().filter(|c| **c != cfg.home_channel) {
        if !channels.iter().any(|(n, _)| n == c) {
            channels.push((c.clone(), c.clone()));
        }
    }
    let opts = |v: &[(String, String)]| v.iter().take(100).map(|(id, name)| json!({ "text": if id == name { id.clone() } else { format!("{name} ({id})") }, "value": id })).collect::<Vec<_>>();
    let state = signed::sign(&app.key, json!({ "a": "scope", "u": user.id, "id": cfg.id, "v": cfg.config_version, "team": team_id }), signed::DIALOG_SECS);
    let mut elements = vec![json!({ "display_name": "Wiki (BookStack)", "name": "bookstack", "type": "bool", "placeholder": "Search and read the wiki", "default": cfg.scope.bookstack.to_string(), "optional": true })];
    if access.gitea || cfg.scope.gitea {
        elements.push(json!({ "display_name": "Code (Gitea)", "name": "gitea", "type": "bool", "placeholder": "Repositories, CODEOWNERS, runbooks, pull requests", "default": cfg.scope.gitea.to_string(), "optional": true }));
    }
    if !projects.is_empty() {
        elements.push(json!({ "display_name": "Redmine projects", "name": "redmine", "type": "select", "multiselect": true, "optional": true, "options": opts(&projects), "default": cfg.scope.redmine_projects.join(","),
            "help_text": "Only projects you can see yourself are listed." }));
    }
    if !channels.is_empty() {
        elements.push(json!({ "display_name": "Other channels it may read", "name": "channels", "type": "select", "multiselect": true, "optional": true, "options": opts(&channels),
            "default": cfg.scope.mattermost_channels.iter().filter(|c| **c != cfg.home_channel).cloned().collect::<Vec<_>>().join(","),
            "help_text": format!("~{} is always included. Only channels you are in are listed.", cfg.home_channel) }));
    }
    let dialog = json!({
        "callback_id": "scope",
        "title": format!("What {} reads", cfg.display_name),
        "introduction_text": format!("Version {}. It always reads **as the person asking**: these choices narrow what it looks at, they never grant anyone more access. Off-limits channels, books and projects never appear (Foo's AI policy).", cfg.config_version),
        "submit_label": "Save",
        "state": state,
        "elements": elements,
    });
    app.mm.open_dialog(trigger_id, &format!("{}/dialog", app.url), dialog).await?;
    Ok(json!({}))
}

/// A multiselect's value: a list, or a comma-separated string, depending on the client.
fn multi(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = match v {
        Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        Value::String(s) => s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
        _ => Vec::new(),
    };
    out.sort();
    out.dedup();
    out
}

fn as_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::String(s) => Some(s == "true"),
        _ => None,
    }
}

async fn submit_scope(app: &App, st: &Value, user: &User, sub: &Value) -> anyhow::Result<Value> {
    let team_id = st["team"].as_str().unwrap_or_default();
    let Some(cur) = app.configs.current(st["id"].as_str().unwrap_or_default()).await? else { return Ok(json!({ "error": "That coworker no longer exists." })) };
    if !can_edit(app, &cur, user, team_id).await? {
        return Ok(json!({ "error": format!("Only {} can change what {} reads.", who_may(&cur, true), cur.display_name) }));
    }
    if Some(cur.config_version as u64) != st["v"].as_u64() {
        return Ok(json!({ "error": format!("Someone saved version {} while you were editing. Close this and run /kraki scope again.", cur.config_version) }));
    }
    // No privilege gain (ADR 0002): what this editor adds, they must be able to access.
    let access = app.systems.of(&app.mm, user, team_id).await;
    let mut new = cur.clone();
    new.scope.bookstack = as_bool(&sub["bookstack"]).unwrap_or(cur.scope.bookstack);
    new.scope.gitea = as_bool(&sub["gitea"]).unwrap_or(cur.scope.gitea);
    if sub.get("redmine").is_some() {
        new.scope.redmine_projects = multi(&sub["redmine"]);
    }
    if sub.get("channels").is_some() {
        let mut ch = multi(&sub["channels"]);
        ch.retain(|c| *c != cur.home_channel);
        ch.insert(0, cur.home_channel.clone());
        new.scope.mattermost_channels = ch;
    }
    let mut errors = serde_json::Map::new();
    if new.scope.gitea && !cur.scope.gitea && !access.gitea {
        errors.insert("gitea".into(), json!("You have no Gitea account, so you can't give it access to code."));
    }
    let bad: Vec<&String> = new.scope.redmine_projects.iter().filter(|p| !cur.scope.redmine_projects.contains(p) && !access.redmine_projects.iter().any(|(id, _)| id == *p)).collect();
    if !bad.is_empty() {
        errors.insert("redmine".into(), json!(format!("You can't see {} yourself, so you can't add it.", bad.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "))));
    }
    let bad: Vec<&String> = new.scope.mattermost_channels.iter().filter(|c| !cur.scope.mattermost_channels.contains(c) && !access.channels.iter().any(|(n, _)| n == *c)).collect();
    if !bad.is_empty() {
        errors.insert("channels".into(), json!(format!("You're not in {}, so you can't add it.", bad.iter().map(|c| format!("~{c}")).collect::<Vec<_>>().join(", "))));
    }
    if !errors.is_empty() {
        return Ok(json!({ "errors": errors }));
    }
    if new.scope == cur.scope {
        return Ok(json!({}));
    }
    let what = format!("now reads {}", scope_line(&new.scope, &cur.home_channel));
    match save(app, &cur, new, user, team_id, &what).await {
        Ok(saved) => {
            // Reading a channel is not answering there: joining another channel needs that
            // channel's admin (ADR 0002), so tell the editor how.
            let away: Vec<String> = saved.scope.mattermost_channels.iter().filter(|c| **c != saved.home_channel).map(|c| format!("~{c}")).collect();
            if !away.is_empty() {
                if let (Some(bot), Ok(home)) = (&saved.bot, home_id(app, &saved, team_id).await) {
                    let text = format!("{} can now read {}. To have it **answer** there too, a channel admin of that channel adds it with `/invite @{bot}`.", saved.display_name, away.join(", "));
                    let _ = app.mm.post("/api/v4/posts/ephemeral", json!({ "user_id": user.id, "post": { "channel_id": home, "message": text } })).await;
                }
            }
            Ok(json!({}))
        }
        Err(SaveError::Invalid(why)) => Ok(json!({ "error": why.join(" ") })),
        Err(e) => Ok(json!({ "error": e.to_string() })),
    }
}

// ---- pause, owners, transfer, delete -----------------------------------------------------------

async fn set_status(app: &App, ctx: &Ctx, args: &[String], status: Status) -> anyhow::Result<Value> {
    let cfg = match resolve(app, ctx, args).await {
        Ok(c) => c,
        Err(e) => return Ok(ephemeral(e)),
    };
    pause_or_resume(app, &cfg, &ctx.user, &ctx.team_id, status).await
}

async fn pause_or_resume(app: &App, cfg: &CoworkerConfig, user: &User, team_id: &str, status: Status) -> anyhow::Result<Value> {
    if !can_edit(app, cfg, user, team_id).await? {
        return Ok(ephemeral(format!("Only {} can pause or resume {}.", who_may(cfg, true), cfg.display_name)));
    }
    if cfg.status == status {
        return Ok(ephemeral(format!("{} is already {}.", cfg.display_name, status.as_str())));
    }
    let mut new = cfg.clone();
    new.status = status;
    let what = if status == Status::Paused { "paused: no answers until it is resumed" } else { "resumed" };
    Ok(match save(app, cfg, new, user, team_id, what).await {
        Ok(s) => ephemeral(format!("{} is {} (version {}).", s.display_name, s.status.as_str(), s.config_version)),
        Err(e) => save_error(e),
    })
}

/// Mattermost usernames in the arguments (`@a @b`).
fn mentioned(args: &[String]) -> Vec<String> {
    args.iter().filter(|a| a.starts_with('@')).map(|a| a.trim_start_matches('@').trim_end_matches([',', '.']).to_lowercase()).collect()
}

async fn owners(app: &App, ctx: &Ctx, args: &[String]) -> anyhow::Result<Value> {
    let cfg = match resolve(app, ctx, args).await {
        Ok(c) => c,
        Err(e) => return Ok(ephemeral(e)),
    };
    if !can_manage(app, &cfg, &ctx.user, &ctx.team_id).await? {
        return Ok(ephemeral(format!("Only {} can name co-owners.", who_may(&cfg, false))));
    }
    let names = mentioned(args);
    if names.len() > config::MAX_CO_OWNERS {
        return Ok(ephemeral(format!("At most {} co-owners.", config::MAX_CO_OWNERS)));
    }
    let home = home_id(app, &cfg, &ctx.team_id).await?;
    for n in &names {
        let Some(u) = app.mm.user_by_name(n).await? else { return Ok(ephemeral(format!("There's no user @{n}."))) };
        if !app.mm.is_channel_member(&home, &u.id).await? {
            return Ok(ephemeral(format!("@{n} isn't a member of ~{}; co-owners come from the home channel.", cfg.home_channel)));
        }
    }
    let mut new = cfg.clone();
    new.co_owners = names.iter().filter(|n| Some(n.as_str()) != cfg.owner.as_deref()).cloned().collect();
    let what = if new.co_owners.is_empty() { "no co-owners".to_string() } else { format!("co-owners: {}", new.co_owners.iter().map(|c| format!("@{c}")).collect::<Vec<_>>().join(", ")) };
    Ok(match save(app, &cfg, new, &ctx.user, &ctx.team_id, &what).await {
        Ok(s) => ephemeral(format!("{} now has {what} (version {}).", s.display_name, s.config_version)),
        Err(e) => save_error(e),
    })
}

async fn transfer(app: &App, ctx: &Ctx, args: &[String]) -> anyhow::Result<Value> {
    let cfg = match resolve(app, ctx, args).await {
        Ok(c) => c,
        Err(e) => return Ok(ephemeral(e)),
    };
    if !can_manage(app, &cfg, &ctx.user, &ctx.team_id).await? {
        return Ok(ephemeral(format!("Only {} can transfer {}.", who_may(&cfg, false), cfg.display_name)));
    }
    let Some(name) = mentioned(args).into_iter().next() else { return Ok(ephemeral("Who to? `/kraki transfer [name] @user`")) };
    let Some(target) = app.mm.user_by_name(&name).await? else { return Ok(ephemeral(format!("There's no user @{name}."))) };
    let home = home_id(app, &cfg, &ctx.team_id).await?;
    if !app.mm.is_channel_member(&home, &target.id).await? {
        return Ok(ephemeral(format!("@{name} isn't a member of ~{}; the owner comes from the home channel.", cfg.home_channel)));
    }
    // Scope is checked again for the new owner (ADR 0004): what they can't access is dropped.
    let access = app.systems.of(&app.mm, &target, &ctx.team_id).await;
    let mut new = cfg.clone();
    let mut dropped = Vec::new();
    if new.scope.gitea && !access.gitea {
        new.scope.gitea = false;
        dropped.push("code (Gitea)".to_string());
    }
    new.scope.redmine_projects.retain(|p| {
        let keep = access.redmine_projects.iter().any(|(id, _)| id == p);
        if !keep {
            dropped.push(format!("Redmine {p}"));
        }
        keep
    });
    let home_name = cfg.home_channel.clone();
    new.scope.mattermost_channels.retain(|c| {
        let keep = *c == home_name || access.channels.iter().any(|(n, _)| n == c);
        if !keep {
            dropped.push(format!("~{c}"));
        }
        keep
    });
    new.owner = Some(target.username.clone());
    new.co_owners.retain(|c| c != &target.username);
    let what = if dropped.is_empty() { format!("owner is now @{}", target.username) } else { format!("owner is now @{}; dropped what they can't access: {}", target.username, dropped.join(", ")) };
    Ok(match save(app, &cfg, new, &ctx.user, &ctx.team_id, &what).await {
        Ok(s) => ephemeral(format!("{}: {what} (version {}).", s.display_name, s.config_version)),
        Err(e) => save_error(e),
    })
}

async fn delete(app: &App, ctx: &Ctx, args: &[String]) -> anyhow::Result<Value> {
    let cfg = match resolve(app, ctx, args).await {
        Ok(c) => c,
        Err(e) => return Ok(ephemeral(e)),
    };
    if !can_manage(app, &cfg, &ctx.user, &ctx.team_id).await? {
        return Ok(ephemeral(format!("Only {} can delete {}.", who_may(&cfg, false), cfg.display_name)));
    }
    if !args.iter().any(|a| a == "confirm") {
        return Ok(ephemeral(format!(
            "This removes **{}** for good: its bot @{} is deactivated and its tokens revoked. Its versions stay in the history. To go ahead: `/kraki delete {} confirm`",
            cfg.display_name,
            cfg.bot.as_deref().unwrap_or("-"),
            cfg.id
        )));
    }
    let mut new = cfg.clone();
    new.status = Status::Deleted;
    // The note goes out before the bot loses its token.
    let saved = match save(app, &cfg, new, &ctx.user, &ctx.team_id, "deleted").await {
        Ok(s) => s,
        Err(e) => return Ok(save_error(e)),
    };
    if let Some(b) = &saved.bot {
        if let Ok(Some(bot)) = app.mm.user_by_name(b).await {
            if let Err(e) = app.mm.retire_bot(&bot.id).await {
                tracing::warn!(coworker = %saved.id, error = %e, "couldn't disable the bot");
            }
        }
    }
    let _ = config_store::put_bot_token(&app.js, &saved.id, "").await;
    Ok(ephemeral(format!("{} is deleted (version {}).", saved.display_name, saved.config_version)))
}

// ---- dialog submissions and buttons ------------------------------------------------------------

/// `POST /dialog`: a submitted dialog. Its state was signed when the dialog was opened.
pub async fn dialog(app: &App, body: &Value) -> Value {
    if body["cancelled"].as_bool() == Some(true) {
        return json!({});
    }
    let Some(st) = signed::verify(&app.key, body["state"].as_str().unwrap_or_default()) else {
        return json!({ "error": "This dialog has expired. Run the command again." });
    };
    let user_id = body["user_id"].as_str().unwrap_or_default();
    if st["u"].as_str() != Some(user_id) {
        return json!({ "error": "This dialog was opened for someone else." });
    }
    let user = match app.mm.user(user_id).await {
        Ok(u) => u,
        Err(e) => return json!({ "error": e.to_string() }),
    };
    let sub = &body["submission"];
    let result = match st["a"].as_str() {
        Some("create") => submit_create(app, &st, &user, sub).await,
        Some("edit") => submit_edit(app, &st, &user, sub).await,
        Some("scope") => submit_scope(app, &st, &user, sub).await,
        _ => Ok(json!({ "error": "Unknown dialog." })),
    };
    result.unwrap_or_else(|e| json!({ "error": format!("Something went wrong: {e}") }))
}

/// `POST /action`: a setup-card button. Its context was signed when the card was posted.
pub async fn action(app: &App, body: &Value) -> Value {
    let reply = |t: String| json!({ "ephemeral_text": t });
    let Some(ctx) = signed::verify(&app.key, body["context"]["s"].as_str().unwrap_or_default()) else {
        return reply("This button is no longer valid.".into());
    };
    let user = match app.mm.user(body["user_id"].as_str().unwrap_or_default()).await {
        Ok(u) => u,
        Err(e) => return reply(e.to_string()),
    };
    let team_id = body["team_id"].as_str().unwrap_or_default().to_string();
    let trigger = body["trigger_id"].as_str().unwrap_or_default().to_string();
    let Ok(Some(cfg)) = app.configs.current(ctx["id"].as_str().unwrap_or_default()).await else { return reply("That coworker no longer exists.".into()) };
    if cfg.status == Status::Deleted {
        return reply("That coworker was deleted.".into());
    }
    let result = match ctx["act"].as_str() {
        Some("edit") => edit_dialog(app, &cfg, &user, &team_id, &trigger).await,
        Some("scope") => scope_dialog(app, &cfg, &user, &team_id, &trigger).await,
        Some("pause") => pause_or_resume(app, &cfg, &user, &team_id, if cfg.status == Status::Paused { Status::Active } else { Status::Paused }).await,
        _ => Ok(ephemeral("Unknown button.")),
    };
    match result {
        Ok(v) => match v["text"].as_str() {
            Some(t) if !t.is_empty() => reply(t.to_string()),
            _ => json!({}),
        },
        Err(e) => reply(format!("Something went wrong: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mention_names_and_multiselect_values() {
        assert!(valid_username("kraki"));
        assert!(valid_username("api.helper-2"));
        assert!(!valid_username("Kraki"));
        assert!(!valid_username("2fast"));
        assert!(!valid_username("ab"));
        assert_eq!(multi(&json!(["eng", "it", "eng"])), vec!["eng", "it"]);
        assert_eq!(multi(&json!("it, eng")), vec!["eng", "it"]);
        assert_eq!(mentioned(&["kraki".into(), "@Lee.Kowalski,".into(), "@sam".into()]), vec!["lee.kowalski", "sam"]);
    }

    #[test]
    fn scope_lines_read_plainly() {
        let s = Scope { gitea: true, bookstack: true, redmine_projects: vec!["eng".into()], mattermost_channels: vec!["team-x".into(), "eng-all".into()], propose_tickets: false };
        assert_eq!(scope_line(&s, "team-x"), "wiki · code (Gitea) · Redmine: eng · channels: ~team-x, ~eng-all");
    }
}
