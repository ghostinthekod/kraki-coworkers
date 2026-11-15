//! Which coworker a command is about, and who may change it (checked live in Mattermost).

use super::{Ctx, Stop, dialog_error, say};
use crate::App;
use crate::mm::User;
use coworker_core::config::{CoworkerConfig, Status};
use serde_json::Value;

/// The coworker a command is about: named (id or @bot), or the only one living in this channel.
pub(super) async fn resolve(app: &App, ctx: &Ctx, args: &[String]) -> Result<CoworkerConfig, Stop> {
    let all: Vec<CoworkerConfig> = app.configs.list().await?.into_iter().filter(|c| c.status != Status::Deleted).collect();
    if let Some(name) = args.iter().find(|a| !a.starts_with('@') && a.as_str() != "confirm") {
        let name = name.trim_start_matches('@').to_lowercase();
        return all.into_iter().find(|c| c.id == name || c.bot.as_deref() == Some(name.as_str())).ok_or_else(|| say(format!("There's no coworker called `{name}`. `/kraki list` shows the ones here.")));
    }
    let mut here: Vec<CoworkerConfig> = all.into_iter().filter(|c| c.home_channel == ctx.channel_name).collect();
    match here.len() {
        1 => Ok(here.remove(0)),
        0 => Err(say(format!("No coworker lives in ~{}. Name one, e.g. `/kraki show kraki`.", ctx.channel_name))),
        _ => Err(say(format!("~{} has several coworkers ({}). Name one.", ctx.channel_name, here.iter().map(|c| format!("`{}`", c.id)).collect::<Vec<_>>().join(", ")))),
    }
}

/// The coworker a dialog was opened for, if it still exists, the person may still edit it, and
/// nobody saved a newer version meanwhile. `command` is the command to run again after a
/// conflict.
pub(super) async fn still_editable(app: &App, st: &Value, user: &User, command: &str) -> Result<CoworkerConfig, Stop> {
    let team_id = st["team"].as_str().unwrap_or_default();
    let cur = app.configs.current(st["id"].as_str().unwrap_or_default()).await?.ok_or_else(|| dialog_error("That coworker no longer exists."))?;
    if !can_edit(app, &cur, user, team_id).await? {
        return Err(dialog_error(format!("Only {} can change {}.", who_may(&cur, true), cur.display_name)));
    }
    if Some(cur.config_version as u64) != st["v"].as_u64() {
        return Err(dialog_error(format!("Someone saved version {} while you were editing. Close this and run /kraki {command} again.", cur.config_version)));
    }
    Ok(cur)
}

/// The home channel's id, looked up in the caller's team first, then in every team.
pub(super) async fn home_id(app: &App, cfg: &CoworkerConfig, team_id: &str) -> anyhow::Result<String> {
    if let Some((id, _, _)) = app.mm.channel_by_name(team_id, &cfg.home_channel).await? {
        return Ok(id);
    }
    for t in app.mm.get("/api/v4/teams?per_page=200").await?.as_array().into_iter().flatten() {
        if let Some((id, _, _)) = app.mm.channel_by_name(t["id"].as_str().unwrap_or_default(), &cfg.home_channel).await? {
            return Ok(id);
        }
    }
    anyhow::bail!("the home channel ~{} doesn't exist", cfg.home_channel)
}

/// Owner, system admin, or a channel admin of the home channel (ADR 0002: also takes over a
/// coworker whose owner left or lost admin).
pub(super) async fn can_manage(app: &App, cfg: &CoworkerConfig, user: &User, team_id: &str) -> anyhow::Result<bool> {
    if user.system_admin || cfg.owner.as_deref() == Some(user.username.as_str()) {
        return Ok(true);
    }
    app.mm.is_channel_admin(&home_id(app, cfg, team_id).await?, &user.id).await
}

/// Managers and co-owners (ADR 0004).
pub(super) async fn can_edit(app: &App, cfg: &CoworkerConfig, user: &User, team_id: &str) -> anyhow::Result<bool> {
    Ok(cfg.co_owners.iter().any(|c| c == &user.username) || can_manage(app, cfg, user, team_id).await?)
}

/// Who may make a change, for the refusal.
pub(super) fn who_may(cfg: &CoworkerConfig, co_owners: bool) -> String {
    let mut who = vec![cfg.owner.as_deref().map(|o| format!("its owner @{o}")).unwrap_or_else(|| "its owner".into())];
    if co_owners && !cfg.co_owners.is_empty() {
        who.push("its co-owners".into());
    }
    who.push(format!("a channel admin of ~{}", cfg.home_channel));
    who.join(", ")
}
