//! `/kraki` (ADR 0002, 0004): the slash command, its dialogs and the setup card's buttons.
//!
//! Who may do what (checked live in Mattermost on every request, never cached; [`permissions`]):
//!   create                      a channel admin of the channel (or a system admin)
//!   edit, scope, pause, resume  the owner, a co-owner, a channel admin of the home channel, a system admin
//!   owners, transfer, delete    the same, except co-owners
//!   show, history, list, help   anyone
//!
//! Every change is a new config version (ADR 0007), checked when saved, and the coworker posts a
//! one-line note in its home channel ([`save`]).

mod create;
mod edit;
mod lifecycle;
mod permissions;
mod read;
mod save;
mod scope;

use crate::App;
use crate::mm::User;
use crate::signed;
use coworker_core::config::Status;
use serde_json::{Value, json};
use std::collections::HashMap;

/// Mattermost limits a dialog textarea to 3,000 characters; the store accepts up to 4,000
/// (the web console, ADR 0004, will allow the rest).
const DIALOG_TEXT_MAX: usize = 3000;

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

pub fn ephemeral(text: impl Into<String>) -> Value {
    json!({ "response_type": "ephemeral", "text": text.into() })
}

/// Who is acting, and where.
struct Ctx {
    team_id: String,
    channel_id: String,
    channel_name: String,
    user: User,
    trigger_id: String,
}

/// How a command ends early: with an answer for the person (a refusal, a dialog error), or with
/// a failure. Commands return `Result<Value, Stop>` and use `?` for both.
enum Stop {
    Say(Value),
    Failed(anyhow::Error),
}

impl<E: Into<anyhow::Error>> From<E> for Stop {
    fn from(e: E) -> Self {
        Stop::Failed(e.into())
    }
}

type Answer = Result<Value, Stop>;

/// An early answer to a slash command, seen only by the person.
fn say(text: impl Into<String>) -> Stop {
    Stop::Say(ephemeral(text))
}

/// An early answer to a dialog: shown on the dialog.
fn dialog_error(text: impl Into<String>) -> Stop {
    Stop::Say(json!({ "error": text.into() }))
}

/// `POST /slash`: Mattermost's slash-command request (form fields).
pub async fn slash(app: &App, form: &HashMap<String, String>) -> Value {
    run_slash(app, form).await.unwrap_or_else(|stop| match stop {
        Stop::Say(v) => v,
        Stop::Failed(e) => ephemeral(format!("Something went wrong: {e}")),
    })
}

async fn run_slash(app: &App, form: &HashMap<String, String>) -> Answer {
    let f = |k: &str| form.get(k).cloned().unwrap_or_default();
    if !app.slash_tokens.iter().any(|t| t == &f("token")) {
        tracing::warn!("slash command with an unknown token");
        return Err(say("This command isn't set up correctly (unknown token). Ask a platform admin to run `cargo xtask bootstrap`."));
    }
    let user = app.mm.user(&f("user_id")).await.map_err(|e| say(format!("I couldn't look you up in Mattermost: {e}")))?;
    let ctx = Ctx { team_id: f("team_id"), channel_id: f("channel_id"), channel_name: f("channel_name"), user, trigger_id: f("trigger_id") };
    let text = f("text");
    let mut words = text.split_whitespace();
    let sub = words.next().unwrap_or("help").to_lowercase();
    let args: Vec<String> = words.map(str::to_string).collect();
    tracing::info!(command = %sub, user = %ctx.user.username, channel = %ctx.channel_name, "/kraki");
    match sub.as_str() {
        "create" => create::open(app, &ctx).await,
        "list" => read::list(app, &ctx).await,
        "show" => read::show(app, &ctx, &args).await,
        "history" => read::history(app, &ctx, &args).await,
        "edit" => edit::open(app, &ctx, &args).await,
        "scope" => scope::open(app, &ctx, &args).await,
        "pause" => lifecycle::set_status(app, &ctx, &args, Status::Paused).await,
        "resume" => lifecycle::set_status(app, &ctx, &args, Status::Active).await,
        "owners" => lifecycle::owners(app, &ctx, &args).await,
        "transfer" => lifecycle::transfer(app, &ctx, &args).await,
        "delete" => lifecycle::delete(app, &ctx, &args).await,
        _ => Ok(ephemeral(HELP)),
    }
}

/// `POST /dialog`: a submitted dialog. Its state was signed when the dialog was opened.
pub async fn dialog(app: &App, body: &Value) -> Value {
    if body["cancelled"].as_bool() == Some(true) {
        return json!({});
    }
    run_dialog(app, body).await.unwrap_or_else(|stop| match stop {
        Stop::Say(v) => v,
        Stop::Failed(e) => json!({ "error": format!("Something went wrong: {e}") }),
    })
}

async fn run_dialog(app: &App, body: &Value) -> Answer {
    let st = signed::verify(&app.key, body["state"].as_str().unwrap_or_default()).ok_or_else(|| dialog_error("This dialog has expired. Run the command again."))?;
    let user_id = body["user_id"].as_str().unwrap_or_default();
    if st["u"].as_str() != Some(user_id) {
        return Err(dialog_error("This dialog was opened for someone else."));
    }
    let user = app.mm.user(user_id).await.map_err(|e| dialog_error(e.to_string()))?;
    let sub = &body["submission"];
    match st["a"].as_str() {
        Some("create") => create::submit(app, &st, &user, sub).await,
        Some("edit") => edit::submit(app, &st, &user, sub).await,
        Some("scope") => scope::submit(app, &st, &user, sub).await,
        _ => Err(dialog_error("Unknown dialog.")),
    }
}

/// `POST /action`: a setup-card button. Its context was signed when the card was posted.
pub async fn action(app: &App, body: &Value) -> Value {
    let reply = |t: String| json!({ "ephemeral_text": t });
    match run_action(app, body).await {
        Ok(v) | Err(Stop::Say(v)) => match v["text"].as_str() {
            Some(t) if !t.is_empty() => reply(t.to_string()),
            _ => json!({}),
        },
        Err(Stop::Failed(e)) => reply(format!("Something went wrong: {e}")),
    }
}

async fn run_action(app: &App, body: &Value) -> Answer {
    let ctx = signed::verify(&app.key, body["context"]["s"].as_str().unwrap_or_default()).ok_or_else(|| say("This button is no longer valid."))?;
    let user = app.mm.user(body["user_id"].as_str().unwrap_or_default()).await.map_err(|e| say(e.to_string()))?;
    let team_id = body["team_id"].as_str().unwrap_or_default();
    let trigger = body["trigger_id"].as_str().unwrap_or_default();
    let Ok(Some(cfg)) = app.configs.current(ctx["id"].as_str().unwrap_or_default()).await else { return Err(say("That coworker no longer exists.")) };
    if cfg.status == Status::Deleted {
        return Err(say("That coworker was deleted."));
    }
    match ctx["act"].as_str() {
        Some("edit") => edit::dialog(app, &cfg, &user, team_id, trigger).await,
        Some("scope") => scope::dialog(app, &cfg, &user, team_id, trigger).await,
        Some("pause") => lifecycle::pause_or_resume(app, &cfg, &user, team_id, if cfg.status == Status::Paused { Status::Active } else { Status::Paused }).await,
        _ => Ok(ephemeral("Unknown button.")),
    }
}

/// The text fields of a dialog submission, trimmed.
fn field(sub: &Value, key: &str) -> String {
    sub[key].as_str().unwrap_or_default().trim().to_string()
}
