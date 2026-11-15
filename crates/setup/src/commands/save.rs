//! Saving a change: a new config version (ADR 0007), its audit record (ADR 0013) and the note in
//! the home channel (ADR 0004).

use super::permissions::home_id;
use super::{Stop, ephemeral};
use crate::App;
use crate::mm::User;
use coworker_core::config::{Change, CoworkerConfig};
use coworker_core::config_store::{self, SaveError};
use serde_json::{Value, json};

/// Saves a changed copy as a new version and posts the change note. `change` is the note text.
pub(super) async fn save(app: &App, start: &CoworkerConfig, mut new: CoworkerConfig, by: &User, team_id: &str, change: &str) -> Result<CoworkerConfig, SaveError> {
    new.change = Change { by: by.username.clone(), at_ms: coworker_core::queue::now_ms(), note: change.to_string() };
    let saved = app.configs.save(new, Some(start.config_version)).await?;
    audit_change(&saved).await;
    note(app, &saved, team_id).await;
    Ok(saved)
}

/// `config_changed` (ADR 0013): who changed which coworker, to which version and state.
pub(super) async fn audit_change(cfg: &CoworkerConfig) {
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

/// A failed save, as an answer to a slash command.
pub(super) fn save_error(e: SaveError) -> Stop {
    Stop::Say(match e {
        SaveError::Conflict { current } => ephemeral(format!("Someone saved version {current} in the meantime. Run the command again to start from it.")),
        SaveError::Invalid(why) => ephemeral(format!("Not saved:\n- {}", why.join("\n- "))),
        SaveError::Store(e) => ephemeral(format!("Not saved: {e}")),
    })
}

/// A failed save, as an answer to a dialog.
pub(super) fn dialog_save_error(e: SaveError) -> Stop {
    match e {
        SaveError::Invalid(why) => field_errors(&why),
        e => Stop::Say(json!({ "error": e.to_string() })),
    }
}

/// Field-level errors for the dialog, or one general error.
pub(super) fn field_errors(why: &[String]) -> Stop {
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
    let answer: Value = if fields.is_empty() { json!({ "error": general.join(" ") }) } else { json!({ "errors": fields }) };
    Stop::Say(answer)
}
