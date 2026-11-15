//! `/kraki edit` and the card's "Edit instructions": name, description, team instructions.

use super::permissions::{can_edit, resolve, still_editable, who_may};
use super::save::{dialog_save_error, field_errors, save};
use super::{Answer, Ctx, DIALOG_TEXT_MAX, field, say};
use crate::App;
use crate::mm::User;
use crate::signed;
use coworker_core::config::{self, CoworkerConfig};
use serde_json::{Value, json};

pub(super) async fn open(app: &App, ctx: &Ctx, args: &[String]) -> Answer {
    let cfg = resolve(app, ctx, args).await?;
    dialog(app, &cfg, &ctx.user, &ctx.team_id, &ctx.trigger_id).await
}

pub(super) async fn dialog(app: &App, cfg: &CoworkerConfig, user: &User, team_id: &str, trigger_id: &str) -> Answer {
    if !can_edit(app, cfg, user, team_id).await? {
        return Err(say(format!("Only {} can change {}.", who_may(cfg, true), cfg.display_name)));
    }
    // Instructions longer than a dialog allows stay as they are.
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

pub(super) async fn submit(app: &App, st: &Value, user: &User, sub: &Value) -> Answer {
    let team_id = st["team"].as_str().unwrap_or_default();
    let cur = still_editable(app, st, user, "edit").await?;
    let (new, what) = edited(&cur, sub);
    if what.is_empty() {
        return Ok(json!({}));
    }
    config::check(&new).map_err(|why| field_errors(&why))?;
    let note = if field(sub, "note").is_empty() { what.join(", ") } else { format!("{} ({})", what.join(", "), field(sub, "note")) };
    let saved = save(app, &cur, new, user, team_id, &note).await.map_err(dialog_save_error)?;
    if saved.display_name != cur.display_name || saved.description != cur.description {
        rename_bot(app, &saved).await;
    }
    Ok(json!({}))
}

/// The config with the dialog's fields, and what changed, in words.
fn edited(cur: &CoworkerConfig, sub: &Value) -> (CoworkerConfig, Vec<String>) {
    let mut new = cur.clone();
    new.display_name = field(sub, "display_name");
    new.description = field(sub, "description");
    if sub.get("instructions").is_some() {
        new.team_instructions = field(sub, "instructions");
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
    (new, what)
}

/// The bot's profile follows the coworker's name and description.
async fn rename_bot(app: &App, cfg: &CoworkerConfig) {
    let Some(b) = &cfg.bot else { return };
    if let Ok(Some(bot)) = app.mm.user_by_name(b).await {
        let _ = app.mm.update_bot(&bot.id, &cfg.display_name, &cfg.description).await;
    }
}
