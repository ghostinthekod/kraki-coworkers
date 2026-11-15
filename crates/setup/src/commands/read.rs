//! The read-only commands: list, show, history.

use super::permissions::resolve;
use super::{Answer, Ctx, ephemeral};
use crate::App;
use coworker_core::config::{CoworkerConfig, Scope, Status};

pub(super) async fn list(app: &App, ctx: &Ctx) -> Answer {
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

pub(super) async fn show(app: &App, ctx: &Ctx, args: &[String]) -> Answer {
    Ok(ephemeral(summary(&resolve(app, ctx, args).await?)))
}

pub(super) async fn history(app: &App, ctx: &Ctx, args: &[String]) -> Answer {
    let cfg = resolve(app, ctx, args).await?;
    let mut lines = vec![format!("Versions of **{}** (`{}`), newest first:", cfg.display_name, cfg.id)];
    for v in app.configs.history(&cfg.id).await?.iter().rev().take(25) {
        lines.push(format!("- **v{}** · {} · @{}: {}", v.config_version, v.status.as_str(), v.change.by, v.change.note));
    }
    lines.push(format!("\nRun the eval suite against one: `cargo xtask eval --config {}@<version>`", cfg.id));
    Ok(ephemeral(lines.join("\n")))
}

/// What a coworker reads, in one line.
pub(super) fn scope_line(s: &Scope, home: &str) -> String {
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
        cfg.template().name,
        scope_line(&cfg.scope, &cfg.home_channel),
        cfg.change.by,
        cfg.change.note,
        cfg.team_instructions.chars().count(),
        cfg.team_instructions.replace('\n', "\n> ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_lines_read_plainly() {
        let s = Scope { gitea: true, bookstack: true, redmine_projects: vec!["eng".into()], mattermost_channels: vec!["team-x".into(), "eng-all".into()], propose_tickets: false };
        assert_eq!(scope_line(&s, "team-x"), "wiki · code (Gitea) · Redmine: eng · channels: ~team-x, ~eng-all");
    }
}
