//! Pause and resume, co-owners, transfer, delete.

use super::permissions::{can_edit, can_manage, home_id, resolve, who_may};
use super::save::{save, save_error};
use super::{Answer, Ctx, Stop, ephemeral, say};
use crate::App;
use crate::access::Access;
use crate::mm::User;
use coworker_core::config::{self, CoworkerConfig, Status};
use coworker_core::config_store;

pub(super) async fn set_status(app: &App, ctx: &Ctx, args: &[String], status: Status) -> Answer {
    let cfg = resolve(app, ctx, args).await?;
    pause_or_resume(app, &cfg, &ctx.user, &ctx.team_id, status).await
}

pub(super) async fn pause_or_resume(app: &App, cfg: &CoworkerConfig, user: &User, team_id: &str, status: Status) -> Answer {
    if !can_edit(app, cfg, user, team_id).await? {
        return Err(say(format!("Only {} can pause or resume {}.", who_may(cfg, true), cfg.display_name)));
    }
    if cfg.status == status {
        return Err(say(format!("{} is already {}.", cfg.display_name, status.as_str())));
    }
    let mut new = cfg.clone();
    new.status = status;
    let what = if status == Status::Paused { "paused: no answers until it is resumed" } else { "resumed" };
    let s = save(app, cfg, new, user, team_id, what).await.map_err(save_error)?;
    Ok(ephemeral(format!("{} is {} (version {}).", s.display_name, s.status.as_str(), s.config_version)))
}

pub(super) async fn owners(app: &App, ctx: &Ctx, args: &[String]) -> Answer {
    let cfg = resolve(app, ctx, args).await?;
    if !can_manage(app, &cfg, &ctx.user, &ctx.team_id).await? {
        return Err(say(format!("Only {} can name co-owners.", who_may(&cfg, false))));
    }
    let names = mentioned(args);
    if names.len() > config::MAX_CO_OWNERS {
        return Err(say(format!("At most {} co-owners.", config::MAX_CO_OWNERS)));
    }
    for n in &names {
        home_member(app, &cfg, &ctx.team_id, n, "co-owners come from the home channel").await?;
    }
    let mut new = cfg.clone();
    new.co_owners = names.iter().filter(|n| Some(n.as_str()) != cfg.owner.as_deref()).cloned().collect();
    let what = if new.co_owners.is_empty() { "no co-owners".to_string() } else { format!("co-owners: {}", new.co_owners.iter().map(|c| format!("@{c}")).collect::<Vec<_>>().join(", ")) };
    let s = save(app, &cfg, new, &ctx.user, &ctx.team_id, &what).await.map_err(save_error)?;
    Ok(ephemeral(format!("{} now has {what} (version {}).", s.display_name, s.config_version)))
}

pub(super) async fn transfer(app: &App, ctx: &Ctx, args: &[String]) -> Answer {
    let cfg = resolve(app, ctx, args).await?;
    if !can_manage(app, &cfg, &ctx.user, &ctx.team_id).await? {
        return Err(say(format!("Only {} can transfer {}.", who_may(&cfg, false), cfg.display_name)));
    }
    let name = mentioned(args).into_iter().next().ok_or_else(|| say("Who to? `/kraki transfer [name] @user`"))?;
    let target = home_member(app, &cfg, &ctx.team_id, &name, "the owner comes from the home channel").await?;
    // Scope is checked again for the new owner (ADR 0004): what they can't access is dropped.
    let access = app.systems.of(&app.mm, &target, &ctx.team_id).await;
    let mut new = cfg.clone();
    let dropped = keep_accessible(&mut new, &access);
    new.owner = Some(target.username.clone());
    new.co_owners.retain(|c| c != &target.username);
    let what = if dropped.is_empty() { format!("owner is now @{}", target.username) } else { format!("owner is now @{}; dropped what they can't access: {}", target.username, dropped.join(", ")) };
    let s = save(app, &cfg, new, &ctx.user, &ctx.team_id, &what).await.map_err(save_error)?;
    Ok(ephemeral(format!("{}: {what} (version {}).", s.display_name, s.config_version)))
}

/// The user `name`, if they are a member of the coworker's home channel.
async fn home_member(app: &App, cfg: &CoworkerConfig, team_id: &str, name: &str, why: &str) -> Result<User, Stop> {
    let user = app.mm.user_by_name(name).await?.ok_or_else(|| say(format!("There's no user @{name}.")))?;
    if !app.mm.is_channel_member(&home_id(app, cfg, team_id).await?, &user.id).await? {
        return Err(say(format!("@{name} isn't a member of ~{}; {why}.", cfg.home_channel)));
    }
    Ok(user)
}

/// Drops from the scope what `access` doesn't reach (the home channel stays); what was dropped.
fn keep_accessible(cfg: &mut CoworkerConfig, access: &Access) -> Vec<String> {
    let mut dropped = Vec::new();
    if cfg.scope.gitea && !access.gitea {
        cfg.scope.gitea = false;
        dropped.push("code (Gitea)".to_string());
    }
    cfg.scope.redmine_projects.retain(|p| {
        let keep = access.redmine_projects.iter().any(|(id, _)| id == p);
        if !keep {
            dropped.push(format!("Redmine {p}"));
        }
        keep
    });
    let home = cfg.home_channel.clone();
    cfg.scope.mattermost_channels.retain(|c| {
        let keep = *c == home || access.channels.iter().any(|(n, _)| n == c);
        if !keep {
            dropped.push(format!("~{c}"));
        }
        keep
    });
    dropped
}

pub(super) async fn delete(app: &App, ctx: &Ctx, args: &[String]) -> Answer {
    let cfg = resolve(app, ctx, args).await?;
    if !can_manage(app, &cfg, &ctx.user, &ctx.team_id).await? {
        return Err(say(format!("Only {} can delete {}.", who_may(&cfg, false), cfg.display_name)));
    }
    if !args.iter().any(|a| a == "confirm") {
        return Err(say(format!(
            "This removes **{}** for good: its bot @{} is deactivated and its tokens revoked. Its versions stay in the history. To go ahead: `/kraki delete {} confirm`",
            cfg.display_name,
            cfg.bot.as_deref().unwrap_or("-"),
            cfg.id
        )));
    }
    let mut new = cfg.clone();
    new.status = Status::Deleted;
    // The note goes out before the bot loses its token.
    let saved = save(app, &cfg, new, &ctx.user, &ctx.team_id, "deleted").await.map_err(save_error)?;
    retire_bot(app, &saved).await;
    Ok(ephemeral(format!("{} is deleted (version {}).", saved.display_name, saved.config_version)))
}

/// The bot is deactivated and its token forgotten.
async fn retire_bot(app: &App, cfg: &CoworkerConfig) {
    if let Some(b) = &cfg.bot
        && let Ok(Some(bot)) = app.mm.user_by_name(b).await
        && let Err(e) = app.mm.retire_bot(&bot.id).await
    {
        tracing::warn!(coworker = %cfg.id, error = %e, "couldn't disable the bot");
    }
    let _ = config_store::put_bot_token(&app.js, &cfg.id, "").await;
}

/// Mattermost usernames in the arguments (`@a @b`).
fn mentioned(args: &[String]) -> Vec<String> {
    args.iter().filter(|a| a.starts_with('@')).map(|a| a.trim_start_matches('@').trim_end_matches([',', '.']).to_lowercase()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mention_names_in_arguments() {
        assert_eq!(mentioned(&["kraki".into(), "@Lee.Kowalski,".into(), "@sam".into()]), vec!["lee.kowalski", "sam"]);
    }
}
