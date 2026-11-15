//! `/kraki create`: the dialog, then the bot, the first config version and the setup card.

use super::read::scope_line;
use super::save::{audit_change, field_errors};
use super::{Answer, Ctx, DIALOG_TEXT_MAX, Stop, dialog_error, field, say};
use crate::App;
use crate::mm::User;
use crate::signed;
use coworker_core::config::{self, Change, CoworkerConfig, Scope, Status, Template};
use coworker_core::config_store;
use coworker_core::offlimits;
use serde_json::{Value, json};

/// Soft cap per home channel (ADR 0002).
const MAX_PER_CHANNEL: usize = 3;

/// Where the coworker will live, from the dialog's signed state.
struct Home<'a> {
    team_id: &'a str,
    channel_id: &'a str,
    channel_name: &'a str,
}

pub(super) async fn open(app: &App, ctx: &Ctx) -> Answer {
    let channel = app.mm.get(&format!("/api/v4/channels/{}", ctx.channel_id)).await?;
    may_create_here(app, ctx, &channel).await?;
    let state = signed::sign(&app.key, json!({ "a": "create", "u": ctx.user.id, "team": ctx.team_id, "cid": ctx.channel_id, "ch": ctx.channel_name }), signed::DIALOG_SECS);
    let display = channel["display_name"].as_str().unwrap_or(&ctx.channel_name);
    app.mm.open_dialog(&ctx.trigger_id, &format!("{}/dialog", app.url), create_dialog(display, state)).await?;
    Ok(json!({}))
}

/// A team channel that isn't off limits, a channel admin asking, and room for another coworker.
async fn may_create_here(app: &App, ctx: &Ctx, channel: &Value) -> Result<(), Stop> {
    if !matches!(channel["type"].as_str(), Some("O") | Some("P")) {
        return Err(say("Run `/kraki create` in the team channel the coworker should belong to, not in a direct message."));
    }
    if offlimits::mattermost_channel(&ctx.channel_name) {
        return Err(say(offlimits::refusal("The channel", &format!("~{}", ctx.channel_name))));
    }
    if !(ctx.user.system_admin || app.mm.is_channel_admin(&ctx.channel_id, &ctx.user.id).await?) {
        return Err(say(format!("Only a channel admin of ~{} can create a coworker here. Ask them, or use `/kraki list` to see the ones you can use.", ctx.channel_name)));
    }
    let here = app.configs.list().await?.into_iter().filter(|c| c.home_channel == ctx.channel_name && c.status != Status::Deleted).count();
    if here >= MAX_PER_CHANNEL {
        return Err(say(format!("~{} already has {here} coworkers, the most a channel can have. Delete one first.", ctx.channel_name)));
    }
    Ok(())
}

fn create_dialog(display: &str, state: String) -> Value {
    let templates: Vec<Value> = config::TEMPLATES.iter().map(|t| json!({ "text": t.name, "value": t.id })).collect();
    json!({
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
    })
}

pub(super) async fn submit(app: &App, st: &Value, user: &User, sub: &Value) -> Answer {
    let s = |k: &str| st[k].as_str().unwrap_or_default();
    let home = Home { team_id: s("team"), channel_id: s("cid"), channel_name: s("ch") };
    // Checked again on submit: admin status may have changed while the dialog was open.
    if !(user.system_admin || app.mm.is_channel_admin(home.channel_id, &user.id).await?) {
        return Err(dialog_error(format!("You're no longer a channel admin of ~{}.", home.channel_name)));
    }
    let username = free_username(app, sub).await?;
    let template = config::template(&field(sub, "template")).unwrap_or(config::TEMPLATES[0]);
    let gitea = template.gitea && app.systems.of(&app.mm, user, home.team_id).await.gitea;
    let cfg = first_version(&username, template, gitea, &home, user, sub);
    config::check(&cfg).map_err(|why| field_errors(&why))?;
    let (bot_id, token) = set_up_bot(app, &cfg, &username, &home).await?;
    let cfg = app.configs.save(cfg, None).await.map_err(|e| e.to_string());
    let cfg = match cfg {
        Ok(c) => c,
        Err(e) => {
            let _ = app.mm.retire_bot(&bot_id).await;
            return Err(dialog_error(e));
        }
    };
    audit_change(&cfg).await;
    tracing::info!(coworker = %cfg.id, owner = %user.username, home = %home.channel_name, "coworker created");
    post_setup_card(app, &cfg, template, &token, &home).await;
    Ok(json!({}))
}

/// The mention name from the dialog, if valid and not taken (by a coworker or a user).
async fn free_username(app: &App, sub: &Value) -> Result<String, Stop> {
    let username = field(sub, "username").trim_start_matches('@').to_lowercase();
    if !valid_username(&username) {
        return Err(Stop::Say(json!({ "errors": { "username": "3–22 characters: lowercase letters, digits, dots and dashes, starting with a letter." } })));
    }
    if app.configs.current(&coworker_id(&username)).await?.is_some() || app.mm.user_by_name(&username).await?.is_some() {
        return Err(Stop::Say(json!({ "errors": { "username": format!("@{username} is already taken. Pick another name.") } })));
    }
    Ok(username)
}

fn valid_username(u: &str) -> bool {
    let mut chars = u.chars();
    (3..=22).contains(&u.len()) && chars.next().is_some_and(|c| c.is_ascii_lowercase()) && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || ".-_".contains(c))
}

fn coworker_id(username: &str) -> String {
    username.replace(['.', '_'], "-")
}

/// Version 0, owned by the person creating it. A first scope the owner can access: wiki, their
/// home channel, code if the template needs it and they have a Gitea account. Redmine projects
/// and other channels: /kraki scope.
fn first_version(username: &str, template: Template, gitea: bool, home: &Home, user: &User, sub: &Value) -> CoworkerConfig {
    let description = field(sub, "description");
    CoworkerConfig {
        id: coworker_id(username),
        config_version: 0,
        display_name: field(sub, "display_name"),
        description: if description.is_empty() { format!("AI coworker of ~{}", home.channel_name) } else { description },
        home_channel: home.channel_name.to_string(),
        template: template.id.to_string(),
        team_instructions: field(sub, "instructions"),
        scope: Scope { gitea, bookstack: true, redmine_projects: Vec::new(), mattermost_channels: vec![home.channel_name.to_string()], propose_tickets: false },
        limits: config::DEFAULT_LIMITS,
        model: config::DEFAULT_MODEL,
        freshness_threshold_days: 365,
        bot: Some(username.to_string()),
        owner: Some(user.username.clone()),
        co_owners: Vec::new(),
        status: Status::Active,
        change: Change { by: user.username.clone(), at_ms: coworker_core::queue::now_ms(), note: "created".into() },
    }
}

/// The bot, in its team and home channel, and its token (only the connector and setup hold it).
/// A bot that couldn't be set up is retired again.
async fn set_up_bot(app: &App, cfg: &CoworkerConfig, username: &str, home: &Home<'_>) -> Result<(String, String), Stop> {
    let bot_id = app.mm.create_bot(username, &cfg.display_name, &cfg.description).await?;
    match bot_in_place(app, &cfg.id, &bot_id, home).await {
        Ok(token) => Ok((bot_id, token)),
        Err(e) => {
            let _ = app.mm.retire_bot(&bot_id).await;
            Err(dialog_error(format!("Couldn't set up the bot: {e}")))
        }
    }
}

async fn bot_in_place(app: &App, id: &str, bot_id: &str, home: &Home<'_>) -> anyhow::Result<String> {
    app.mm.add_to_team(home.team_id, bot_id).await?;
    app.mm.add_to_channel(home.channel_id, bot_id).await?;
    let token = app.mm.create_token(bot_id).await?;
    config_store::put_bot_token(&app.js, id, &token).await?;
    Ok(token)
}

/// The setup card (ADR 0004), posted by the new coworker in its home channel.
async fn post_setup_card(app: &App, cfg: &CoworkerConfig, template: Template, token: &str, home: &Home<'_>) {
    let bot = cfg.bot.as_deref().unwrap_or_default();
    let card = format!(
        "#### :wave: Hi, I'm {} (@{bot})\n{}\n\nAsk me by mentioning **@{bot}** here, or in a direct message. I look things up **as the person asking**, so I never show anyone more than they could open themselves.\n\n- Owner: @{} · template: {} · version {}\n- I can read: {}",
        cfg.display_name,
        cfg.description,
        cfg.owner.as_deref().unwrap_or_default(),
        template.name,
        cfg.config_version,
        scope_line(&cfg.scope, home.channel_name)
    );
    let action = |name: &str, act: &str, style: &str| {
        json!({ "id": act.replace('-', ""), "name": name, "style": style, "integration": { "url": format!("{}/action", app.url), "context": { "s": signed::sign(&app.key, json!({ "act": act, "id": cfg.id }), 0) } } })
    };
    let props = json!({ "attachments": [{ "text": "Set me up:", "actions": [action("Edit instructions", "edit", "primary"), action("Choose what I read", "scope", "default"), action("Pause", "pause", "danger")] }] });
    if let Err(e) = app.mm.post_as(token, home.channel_id, &card, Some(props)).await {
        tracing::warn!(coworker = %cfg.id, error = %e, "couldn't post the setup card");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mention_names() {
        assert!(valid_username("kraki"));
        assert!(valid_username("api.helper-2"));
        assert!(!valid_username("Kraki"));
        assert!(!valid_username("2fast"));
        assert!(!valid_username("ab"));
        assert_eq!(coworker_id("api.helper_2"), "api-helper-2");
    }
}
