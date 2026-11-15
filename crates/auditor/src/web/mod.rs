//! The alerts page (ADR 0014, docs/tickets/P3.1-02): plain server-rendered HTML for platform
//! admins. It reads the audit database (as audit_reader) and shows nothing that isn't there.
//!
//!   GET  /login, POST /login        one account per admin, passwords stored hashed (argon2id)
//!   GET  /alerts                    list, newest first, with filters; refreshes every 15 s
//!   GET  /alerts/{id}               the events behind the alert, trace links, the person's other alerts
//!   POST /alerts/{id}/handled       records `alert_handled` (admin, note); rows are never changed
//!
//! Opening an alert records `alert_viewed`, so it's clear who looked at whose refusals.

mod auth;
mod detail;
mod list;

pub use auth::parse_admins;
use auth::{login, login_page, logout};
use detail::{detail, handled};
use list::list;

use crate::App;
use crate::store::{COLUMNS, Row2, row};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::Router;
use std::sync::Arc;

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(|| async { Redirect::to("/alerts") }))
        .route("/login", get(login_page).post(login))
        .route("/logout", post(logout))
        .route("/alerts", get(list))
        .route("/alerts/{id}", get(detail))
        .route("/alerts/{id}/handled", post(handled))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(app)
}

pub(super) fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

pub(super) fn opt(s: &Option<String>) -> String {
    esc(s.as_deref().unwrap_or("—"))
}

pub(super) fn page(title: &str, user: Option<&str>, refresh: bool, body: &str) -> Html<String> {
    let who = user.map(|u| format!("<form method=\"post\" action=\"/logout\" class=\"who\">Signed in as <b>{}</b> <button>Sign out</button></form>", esc(u))).unwrap_or_default();
    let meta = if refresh { "<meta http-equiv=\"refresh\" content=\"15\">" } else { "" };
    Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">{meta}<title>{} · Guardrail alerts</title><style>{CSS}</style></head><body><header><a href=\"/alerts\" class=\"brand\">Guardrail alerts</a>{who}</header><main>{body}</main></body></html>",
        esc(title)
    ))
}

pub(super) const CSS: &str = r#"
:root { --bg:#f4f6f8; --surface:#fff; --fg:#141a22; --muted:#586273; --line:#d9dee6; --accent:#1f5fbf; --warn:#9a5b00; --warn-soft:#fdf1df; --ok:#1d7a4c; --ok-soft:#e3f4ea; color-scheme: light; }
@media (prefers-color-scheme: dark) { :root { --bg:#0e1218; --surface:#151a22; --fg:#e5e9f0; --muted:#9aa4b4; --line:#29313d; --accent:#7fa8ff; --warn:#f0b45c; --warn-soft:#2b2214; --ok:#62c994; --ok-soft:#14271d; color-scheme: dark; } }
* { box-sizing: border-box; }
body { margin: 0; background: var(--bg); color: var(--fg); font: 15px/1.55 "Segoe UI", system-ui, sans-serif; }
header { display: flex; justify-content: space-between; align-items: center; gap: 12px; padding: 12px max(16px, 3vw); border-bottom: 1px solid var(--line); background: var(--surface); flex-wrap: wrap; }
.brand { font-weight: 600; color: var(--fg); text-decoration: none; font-size: 17px; }
.who { color: var(--muted); margin: 0; }
main { padding: 20px max(16px, 3vw); max-width: 1200px; }
a { color: var(--accent); }
h1 { font-size: 22px; margin: 0 0 6px; } h2 { font-size: 17px; margin: 22px 0 8px; }
.muted { color: var(--muted); }
.wrap { overflow-x: auto; background: var(--surface); border: 1px solid var(--line); border-radius: 10px; }
table { border-collapse: collapse; width: 100%; font-size: 14px; }
th, td { text-align: left; padding: 8px 10px; border-bottom: 1px solid var(--line); vertical-align: top; }
th { font-size: 12px; text-transform: uppercase; letter-spacing: .05em; color: var(--muted); }
tr:last-child td { border-bottom: 0; }
code { font-family: ui-monospace, Consolas, monospace; font-size: 13px; }
.pill { display: inline-block; padding: 1px 8px; border-radius: 999px; font-size: 12px; font-weight: 600; }
.new { background: var(--warn-soft); color: var(--warn); } .handled { background: var(--ok-soft); color: var(--ok); }
form.filters { display: flex; gap: 8px; flex-wrap: wrap; align-items: end; margin: 12px 0; }
label { display: grid; gap: 2px; font-size: 12px; color: var(--muted); }
input, select, textarea, button { font: inherit; color: var(--fg); background: var(--surface); border: 1px solid var(--line); border-radius: 6px; padding: 5px 8px; }
button { cursor: pointer; } button.primary { background: var(--accent); color: #fff; border-color: var(--accent); }
.card { background: var(--surface); border: 1px solid var(--line); border-radius: 10px; padding: 14px 16px; max-width: 760px; }
.login { max-width: 360px; margin: 40px auto; display: grid; gap: 10px; }
.error { color: var(--warn); }
"#;

/// An alert with its state, from the `alert_sent` row and any `alert_handled` rows.
pub(super) struct Alert {
    pub(super) sent: Row2,
    pub(super) handled: Option<(String, String, String)>,
    pub(super) coworkers: Vec<String>,
}

pub(super) async fn load_alerts(app: &App, where_extra: &str, params: &[&(dyn tokio_postgres::types::ToSql + Sync)]) -> anyhow::Result<Vec<Alert>> {
    let rows = app
        .reader
        .query(&format!("SELECT {COLUMNS} FROM audit.event WHERE event = 'alert_sent' {where_extra} ORDER BY ts DESC LIMIT 200"), params)
        .await?;
    let mut out = Vec::new();
    for r in rows {
        let sent = row(&r);
        let h = app
            .reader
            .query(
                "SELECT requester, to_char(ts AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI') || ' UTC', coalesce(reason, '') FROM audit.event
                  WHERE event = 'alert_handled' AND resource_id = $1 ORDER BY ts DESC LIMIT 1",
                &[&sent.event_id],
            )
            .await?;
        let handled = h.first().map(|r| (r.get::<_, Option<String>>(0).unwrap_or_default(), r.get(1), r.get(2)));
        let ids = event_ids(&sent);
        let cw = app
            .reader
            .query("SELECT DISTINCT coworker FROM audit.event WHERE event_id::text = ANY($1) AND coworker IS NOT NULL", &[&ids])
            .await?;
        out.push(Alert { sent, handled, coworkers: cw.iter().map(|r| r.get(0)).collect() });
    }
    Ok(out)
}

/// The page's answer when the audit database can't be read or written.
pub(super) fn unavailable(user: &str, title: &str, why: &str) -> Response {
    (StatusCode::SERVICE_UNAVAILABLE, page(title, Some(user), false, &format!("<p class=\"error\">{}</p>", esc(why)))).into_response()
}

/// The ids of the events behind an alert (`detail.events`).
pub(super) fn event_ids(sent: &Row2) -> Vec<String> {
    sent.detail["events"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_is_escaped() {
        assert_eq!(esc("<script>\"x\"</script>"), "&lt;script&gt;&quot;x&quot;&lt;/script&gt;");
    }
}
