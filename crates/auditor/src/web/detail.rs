//! `GET /alerts/{id}` and `POST /alerts/{id}/handled`: one alert, the events behind it.

use super::auth::{admin, to_login};
use super::{Alert, esc, event_ids, load_alerts, opt, page, unavailable};
use crate::App;
use crate::store::{COLUMNS, Row2, row};
use axum::extract::{Form, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use coworker_core::audit::{self, AuditEvent};
use serde::Deserialize;
use std::sync::Arc;
use std::time::Duration;

pub(super) async fn detail(State(app): State<Arc<App>>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    let Some(user) = admin(&app, &headers).await else { return to_login() };
    let alert = match load_alerts(&app, "AND event_id::text = $1", &[&id]).await {
        Ok(mut a) if !a.is_empty() => a.remove(0),
        Ok(_) => return (StatusCode::NOT_FOUND, page("Not found", Some(&user), false, "<p>No such alert.</p>")).into_response(),
        Err(e) => return unavailable(&user, "Alert", &e.to_string()),
    };
    if let Err(e) = record_view(&user, &id).await {
        return unavailable(&user, "Alert", &format!("Not shown: the view can't be recorded ({e})."));
    }
    let person = alert.sent.resource_id.as_deref();
    let mut body = alert_header(&alert, &id);
    body.push_str(&events_table(&app, &alert_events(&app, &alert).await));
    if let Some(p) = person {
        body.push_str(&other_alerts(&app, p, &id).await);
    }
    body.push_str(&format!("<h2>Query it yourself</h2><pre><code>cargo xtask audit{}</code></pre>", person.map(|p| format!(" --requester {} --since 1d", esc(p))).unwrap_or_else(|| " --since 1d".into())));
    page("Alert", Some(&user), false, &body).into_response()
}

/// Who looked at whose refusals (ADR 0014).
pub(super) async fn record_view(user: &str, id: &str) -> Result<(), audit::AuditUnavailable> {
    let mut viewed = AuditEvent::new("auditor", "alert_viewed");
    viewed.requester = Some(user.to_string());
    viewed.resource_system = Some("alert".into());
    viewed.resource_id = Some(id.to_string());
    viewed.outcome = Some("viewed".into());
    audit::publish(viewed).await
}

/// The alert's title line, and whether it is handled (or the form to mark it so).
pub(super) fn alert_header(alert: &Alert, id: &str) -> String {
    let mut head = format!(
        "<p><a href=\"/alerts\">← All alerts</a></p><h1>{} alert{}</h1><p class=\"muted\">{} · {} events · <code>{}</code></p>",
        opt(&alert.sent.tool_or_rule),
        alert.sent.resource_id.as_deref().map(|p| format!(": @{}", esc(p))).unwrap_or_default(),
        esc(&alert.sent.ts),
        alert.sent.detail["count"],
        esc(id)
    );
    head.push_str(&match &alert.handled {
        Some((by, at, note)) => format!(
            "<p class=\"card\"><span class=\"pill handled\">handled</span> by @{} at {}{}</p>",
            esc(by),
            esc(at),
            if note.is_empty() { String::new() } else { format!(": “{}”", esc(note)) }
        ),
        None => format!(
            "<form method=\"post\" action=\"/alerts/{}/handled\" class=\"card filters\"><span class=\"pill new\">new</span><label style=\"flex:1;min-width:220px\">Note (optional)<input name=\"note\" maxlength=\"300\" placeholder=\"Talked to them; honest questions\"></label><button class=\"primary\">Mark handled</button></form>",
            esc(id)
        ),
    });
    head
}

/// The audit events the alert was raised for, oldest first.
pub(super) async fn alert_events(app: &App, alert: &Alert) -> Vec<Row2> {
    let ids = event_ids(&alert.sent);
    app.reader.query(&format!("SELECT {COLUMNS} FROM audit.event WHERE event_id::text = ANY($1) ORDER BY ts"), &[&ids]).await.map(|r| r.iter().map(row).collect()).unwrap_or_default()
}

pub(super) fn events_table(app: &App, events: &[Row2]) -> String {
    let mut table = String::from("<h2>The events behind it</h2><p class=\"muted\">No question text or tool results are stored. To see what happened in a run, open its trace (Langfuse, under its own access rules).</p><div class=\"wrap\"><table><thead><tr><th>Time</th><th>Event</th><th>Coworker</th><th>Rule or tool</th><th>Resource</th><th>Outcome</th><th>Reason</th><th>Trace</th></tr></thead><tbody>");
    for e in events {
        let trace = e.trace_id.as_deref().map(|t| format!("<a href=\"{}/traces/{}\" target=\"_blank\" rel=\"noopener\">open</a>", esc(&app.langfuse), esc(t))).unwrap_or_else(|| "—".into());
        table.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{trace}</td></tr>",
            esc(&e.ts),
            esc(&e.event),
            opt(&e.coworker),
            opt(&e.tool_or_rule),
            resource_cell(e),
            opt(&e.outcome),
            opt(&e.reason)
        ));
    }
    table.push_str("</tbody></table></div>");
    table
}

/// What an event was about. A guard verdict names what it found (channels, patterns), never
/// the text.
pub(super) fn resource_cell(e: &Row2) -> String {
    match (&e.resource_system, &e.resource_id) {
        (Some(s), Some(r)) => format!("{}: {}", esc(s), esc(r)),
        (_, Some(r)) => esc(r),
        _ => {
            let named: Vec<String> = ["channels", "patterns", "kinds"]
                .iter()
                .filter_map(|k| e.detail[*k].as_array().map(|a| format!("{k}: {}", a.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(", "))))
                .collect();
            let place = e.audience.as_deref().map(|a| format!("in {}", esc(a))).unwrap_or_else(|| "—".into());
            if named.is_empty() { place } else { format!("{} · {place}", esc(&named.join(" · "))) }
        }
    }
}

/// The person's other alerts, as links; nothing when they can't be read.
pub(super) async fn other_alerts(app: &App, person: &str, id: &str) -> String {
    let Ok(others) = load_alerts(app, "AND resource_id = $1 AND event_id::text <> $2", &[&person, &id]).await else { return String::new() };
    let mut out = format!("<h2>Other alerts about @{}</h2>", esc(person));
    if others.is_empty() {
        out.push_str("<p class=\"muted\">None.</p>");
        return out;
    }
    out.push_str("<ul>");
    for o in others {
        out.push_str(&format!("<li><a href=\"/alerts/{}\">{}</a> · {} · {}</li>", esc(&o.sent.event_id), esc(&o.sent.ts), opt(&o.sent.tool_or_rule), if o.handled.is_some() { "handled" } else { "new" }));
    }
    out.push_str("</ul>");
    out
}

#[derive(Deserialize)]
pub(super) struct HandledForm {
    #[serde(default)]
    pub(super) note: String,
}

pub(super) async fn handled(State(app): State<Arc<App>>, headers: HeaderMap, Path(id): Path<String>, Form(f): Form<HandledForm>) -> Response {
    let Some(user) = admin(&app, &headers).await else { return to_login() };
    let mut ev = AuditEvent::new("auditor", "alert_handled");
    ev.requester = Some(user.clone());
    ev.resource_system = Some("alert".into());
    ev.resource_id = Some(id.clone());
    ev.outcome = Some("handled".into());
    ev.reason = Some(f.note.chars().take(300).collect());
    if let Err(e) = audit::publish(ev).await {
        return unavailable(&user, "Alert", &format!("Not saved: {e}"));
    }
    // Wait (briefly) until the auditor has stored it, so the page shows the new state.
    for _ in 0..20 {
        let done = app.reader.query("SELECT 1 FROM audit.event WHERE event = 'alert_handled' AND resource_id = $1", &[&id]).await.map(|r| !r.is_empty()).unwrap_or(false);
        if done {
            break;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    Redirect::to(&format!("/alerts/{id}")).into_response()
}

