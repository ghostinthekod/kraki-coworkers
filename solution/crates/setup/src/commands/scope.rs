//! `/kraki scope` and the card's "Choose what I read". No privilege gain (ADR 0002): the editor
//! can only add what they can access themselves.

use super::permissions::{can_edit, home_id, resolve, still_editable, who_may};
use super::read::scope_line;
use super::save::{dialog_save_error, save};
use super::{Answer, Ctx, Stop, say};
use crate::App;
use crate::access::Access;
use crate::mm::User;
use crate::signed;
use coworker_core::config::CoworkerConfig;
use serde_json::{Map, Value, json};

/// (id, label) pairs for a dialog select.
type Options = Vec<(String, String)>;

pub(super) async fn open(app: &App, ctx: &Ctx, args: &[String]) -> Answer {
    let cfg = resolve(app, ctx, args).await?;
    dialog(app, &cfg, &ctx.user, &ctx.team_id, &ctx.trigger_id).await
}

pub(super) async fn dialog(app: &App, cfg: &CoworkerConfig, user: &User, team_id: &str, trigger_id: &str) -> Answer {
    if !can_edit(app, cfg, user, team_id).await? {
        return Err(say(format!("Only {} can change what {} reads.", who_may(cfg, true), cfg.display_name)));
    }
    let access = app.systems.of(&app.mm, user, team_id).await;
    let state = signed::sign(&app.key, json!({ "a": "scope", "u": user.id, "id": cfg.id, "v": cfg.config_version, "team": team_id }), signed::DIALOG_SECS);
    let dialog = json!({
        "callback_id": "scope",
        "title": format!("What {} reads", cfg.display_name),
        "introduction_text": format!("Version {}. It always reads **as the person asking**: these choices narrow what it looks at, they never grant anyone more access. Off-limits channels, books and projects never appear (Foo's AI policy).", cfg.config_version),
        "submit_label": "Save",
        "state": state,
        "elements": elements(cfg, &access),
    });
    app.mm.open_dialog(trigger_id, &format!("{}/dialog", app.url), dialog).await?;
    Ok(json!({}))
}

/// The dialog's fields. Options: what the editor can access, plus what is already in scope
/// (kept, even when the editor couldn't add it themselves).
fn elements(cfg: &CoworkerConfig, access: &Access) -> Vec<Value> {
    let projects = with_current(access.redmine_projects.clone(), &cfg.scope.redmine_projects);
    let others: Vec<String> = cfg.scope.mattermost_channels.iter().filter(|c| **c != cfg.home_channel).cloned().collect();
    let channels = with_current(access.channels.iter().filter(|(n, _)| n != &cfg.home_channel).cloned().collect(), &others);
    let mut elements = vec![json!({ "display_name": "Wiki (BookStack)", "name": "bookstack", "type": "bool", "placeholder": "Search and read the wiki", "default": cfg.scope.bookstack.to_string(), "optional": true })];
    if access.gitea || cfg.scope.gitea {
        elements.push(json!({ "display_name": "Code (Gitea)", "name": "gitea", "type": "bool", "placeholder": "Repositories, CODEOWNERS, runbooks, pull requests", "default": cfg.scope.gitea.to_string(), "optional": true }));
    }
    if !projects.is_empty() {
        elements.push(json!({ "display_name": "Redmine projects", "name": "redmine", "type": "select", "multiselect": true, "optional": true, "options": options(&projects), "default": cfg.scope.redmine_projects.join(","),
            "help_text": "Only projects you can see yourself are listed." }));
    }
    if !channels.is_empty() {
        elements.push(json!({ "display_name": "Other channels it may read", "name": "channels", "type": "select", "multiselect": true, "optional": true, "options": options(&channels),
            "default": others.join(","),
            "help_text": format!("~{} is always included. Only channels you are in are listed.", cfg.home_channel) }));
    }
    elements
}

/// The options, plus each current value that isn't among them.
fn with_current(mut options: Options, current: &[String]) -> Options {
    for c in current {
        if !options.iter().any(|(id, _)| id == c) {
            options.push((c.clone(), c.clone()));
        }
    }
    options
}

fn options(v: &[(String, String)]) -> Vec<Value> {
    v.iter().take(100).map(|(id, name)| json!({ "text": if id == name { id.clone() } else { format!("{name} ({id})") }, "value": id })).collect()
}

pub(super) async fn submit(app: &App, st: &Value, user: &User, sub: &Value) -> Answer {
    let team_id = st["team"].as_str().unwrap_or_default();
    let cur = still_editable(app, st, user, "scope").await?;
    let access = app.systems.of(&app.mm, user, team_id).await;
    let new = chosen(&cur, sub);
    let errors = not_yours(&cur, &new, &access);
    if !errors.is_empty() {
        return Err(Stop::Say(json!({ "errors": errors })));
    }
    if new.scope == cur.scope {
        return Ok(json!({}));
    }
    let what = format!("now reads {}", scope_line(&new.scope, &cur.home_channel));
    let saved = save(app, &cur, new, user, team_id, &what).await.map_err(dialog_save_error)?;
    explain_answering_elsewhere(app, &saved, user, team_id).await;
    Ok(json!({}))
}

/// The config with the scope chosen in the dialog; the home channel always stays first.
fn chosen(cur: &CoworkerConfig, sub: &Value) -> CoworkerConfig {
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
    new
}

/// What the editor added but can't access themselves, per dialog field.
fn not_yours(cur: &CoworkerConfig, new: &CoworkerConfig, access: &Access) -> Map<String, Value> {
    let mut errors = Map::new();
    if new.scope.gitea && !cur.scope.gitea && !access.gitea {
        errors.insert("gitea".into(), json!("You have no Gitea account, so you can't give it access to code."));
    }
    let projects: Vec<&str> = new.scope.redmine_projects.iter().filter(|p| !cur.scope.redmine_projects.contains(p) && !access.redmine_projects.iter().any(|(id, _)| id == *p)).map(String::as_str).collect();
    if !projects.is_empty() {
        errors.insert("redmine".into(), json!(format!("You can't see {} yourself, so you can't add it.", projects.join(", "))));
    }
    let channels: Vec<String> = new.scope.mattermost_channels.iter().filter(|c| !cur.scope.mattermost_channels.contains(c) && !access.channels.iter().any(|(n, _)| n == *c)).map(|c| format!("~{c}")).collect();
    if !channels.is_empty() {
        errors.insert("channels".into(), json!(format!("You're not in {}, so you can't add it.", channels.join(", "))));
    }
    errors
}

/// Reading a channel is not answering there: joining another channel needs that channel's admin
/// (ADR 0002), so the editor is told how.
async fn explain_answering_elsewhere(app: &App, saved: &CoworkerConfig, user: &User, team_id: &str) {
    let away: Vec<String> = saved.scope.mattermost_channels.iter().filter(|c| **c != saved.home_channel).map(|c| format!("~{c}")).collect();
    if away.is_empty() {
        return;
    }
    if let (Some(bot), Ok(home)) = (&saved.bot, home_id(app, saved, team_id).await) {
        let text = format!("{} can now read {}. To have it **answer** there too, a channel admin of that channel adds it with `/invite @{bot}`.", saved.display_name, away.join(", "));
        let _ = app.mm.post("/api/v4/posts/ephemeral", json!({ "user_id": user.id, "post": { "channel_id": home, "message": text } })).await;
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiselect_values() {
        assert_eq!(multi(&json!(["eng", "it", "eng"])), vec!["eng", "it"]);
        assert_eq!(multi(&json!("it, eng")), vec!["eng", "it"]);
    }
}
