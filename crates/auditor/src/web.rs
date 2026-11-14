//! The alerts page (ADR 0014, docs/tickets/P3.1-02): plain server-rendered HTML for platform
//! admins. It reads the audit database (as audit_reader) and shows nothing that isn't there.
//!
//!   GET  /login, POST /login        one account per admin, passwords stored hashed (argon2id)
//!   GET  /alerts                    list, newest first, with filters; refreshes every 15 s
//!   GET  /alerts/{id}               the events behind the alert, trace links, the person's other alerts
//!   POST /alerts/{id}/handled       records `alert_handled` (admin, note); rows are never changed
//!
//! Opening an alert records `alert_viewed`, so it's clear who looked at whose refusals.

use crate::App;
use crate::store::{COLUMNS, Row2, row};
use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::Router;
use coworker_core::audit::{self, AuditEvent};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

const COOKIE: &str = "auditor_session";
const SESSION: Duration = Duration::from_secs(8 * 3600);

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

/// `admin:<salt hex>:<argon2id hash hex>,...` from AUDITOR_ADMINS (written by cargo xtask bootstrap).
pub fn parse_admins(spec: &str) -> HashMap<String, (Vec<u8>, Vec<u8>)> {
    spec.split(',')
        .filter_map(|e| {
            let mut p = e.trim().splitn(3, ':');
            let (user, salt, hash) = (p.next()?, p.next()?, p.next()?);
            Some((user.to_string(), (hex::decode(salt).ok()?, hex::decode(hash).ok()?)))
        })
        .collect()
}

pub fn hash_password(password: &str, salt: &[u8]) -> Vec<u8> {
    let mut out = [0u8; 32];
    argon2::Argon2::default().hash_password_into(password.as_bytes(), salt, &mut out).expect("argon2 accepts a 16-byte salt");
    out.to_vec()
}

fn check_password(app: &App, user: &str, password: &str) -> bool {
    let Some((salt, want)) = app.admins.get(user) else { return false };
    let got = hash_password(password, salt);
    got.len() == want.len() && got.iter().zip(want).fold(0u8, |a, (x, y)| a | (x ^ y)) == 0
}

/// The signed-in admin, if the session cookie is valid.
async fn admin(app: &App, headers: &HeaderMap) -> Option<String> {
    let cookie = headers.get(header::COOKIE)?.to_str().ok()?;
    let sid = cookie.split(';').find_map(|c| c.trim().strip_prefix(&format!("{COOKIE}=")))?;
    let mut sessions = app.sessions.write().await;
    sessions.retain(|_, (_, t)| t.elapsed() < SESSION);
    sessions.get(sid).map(|(u, _)| u.clone())
}

fn to_login() -> Response {
    Redirect::to("/login").into_response()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

fn opt(s: &Option<String>) -> String {
    esc(s.as_deref().unwrap_or("—"))
}

fn page(title: &str, user: Option<&str>, refresh: bool, body: &str) -> Html<String> {
    let who = user.map(|u| format!("<form method=\"post\" action=\"/logout\" class=\"who\">Signed in as <b>{}</b> <button>Sign out</button></form>", esc(u))).unwrap_or_default();
    let meta = if refresh { "<meta http-equiv=\"refresh\" content=\"15\">" } else { "" };
    Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">{meta}<title>{} · Guardrail alerts</title><style>{CSS}</style></head><body><header><a href=\"/alerts\" class=\"brand\">Guardrail alerts</a>{who}</header><main>{body}</main></body></html>",
        esc(title)
    ))
}

const CSS: &str = r#"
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

// ---- sign-in -------------------------------------------------------------------------------

async fn login_page() -> Html<String> {
    page("Sign in", None, false, &login_form(""))
}

fn login_form(error: &str) -> String {
    format!(
        "<form method=\"post\" action=\"/login\" class=\"card login\"><h1>Sign in</h1><p class=\"muted\">Platform admins only. This page names people.</p>{}<label>User<input name=\"user\" autocomplete=\"username\" required></label><label>Password<input name=\"password\" type=\"password\" autocomplete=\"current-password\" required></label><button class=\"primary\">Sign in</button></form>",
        if error.is_empty() { String::new() } else { format!("<p class=\"error\">{}</p>", esc(error)) }
    )
}

#[derive(Deserialize)]
struct LoginForm {
    user: String,
    password: String,
}

async fn login(State(app): State<Arc<App>>, Form(f): Form<LoginForm>) -> Response {
    if !check_password(&app, &f.user, &f.password) {
        tracing::warn!(user = %f.user, "alerts page: sign-in refused");
        return (StatusCode::UNAUTHORIZED, page("Sign in", None, false, &login_form("Wrong user or password."))).into_response();
    }
    let sid = uuid::Uuid::new_v4().simple().to_string() + &uuid::Uuid::new_v4().simple().to_string();
    app.sessions.write().await.insert(sid.clone(), (f.user.clone(), Instant::now()));
    tracing::info!(user = %f.user, "alerts page: signed in");
    (
        [(header::SET_COOKIE, format!("{COOKIE}={sid}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}", SESSION.as_secs()))],
        Redirect::to("/alerts"),
    )
        .into_response()
}

async fn logout(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Some(cookie) = headers.get(header::COOKIE).and_then(|c| c.to_str().ok()) {
        if let Some(sid) = cookie.split(';').find_map(|c| c.trim().strip_prefix(&format!("{COOKIE}="))) {
            app.sessions.write().await.remove(sid);
        }
    }
    ([(header::SET_COOKIE, format!("{COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0"))], Redirect::to("/login")).into_response()
}

// ---- list ----------------------------------------------------------------------------------

#[derive(Deserialize, Default)]
struct Filters {
    #[serde(default)]
    state: String,
    #[serde(default)]
    rule: String,
    #[serde(default)]
    person: String,
    #[serde(default)]
    coworker: String,
    #[serde(default)]
    since: String,
}

/// An alert with its state, from the `alert_sent` row and any `alert_handled` rows.
struct Alert {
    sent: Row2,
    handled: Option<(String, String, String)>,
    coworkers: Vec<String>,
}

async fn load_alerts(app: &App, where_extra: &str, params: &[&(dyn tokio_postgres::types::ToSql + Sync)]) -> anyhow::Result<Vec<Alert>> {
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
        let ids: Vec<String> = sent.detail["events"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
        let cw = app
            .reader
            .query("SELECT DISTINCT coworker FROM audit.event WHERE event_id::text = ANY($1) AND coworker IS NOT NULL", &[&ids])
            .await?;
        out.push(Alert { sent, handled, coworkers: cw.iter().map(|r| r.get(0)).collect() });
    }
    Ok(out)
}

async fn list(State(app): State<Arc<App>>, headers: HeaderMap, Query(f): Query<Filters>) -> Response {
    let Some(user) = admin(&app, &headers).await else { return to_login() };
    let since_days: i32 = match f.since.as_str() {
        "1d" => 1,
        "30d" => 30,
        "all" => 3650,
        _ => 7,
    };
    let rule = f.rule.trim().to_string();
    let person = f.person.trim().trim_start_matches('@').to_string();
    let alerts = match load_alerts(
        &app,
        "AND ts > now() - make_interval(days => $1) AND ($2 = '' OR tool_or_rule = $2) AND ($3 = '' OR resource_id = $3)",
        &[&since_days, &rule, &person],
    )
    .await
    {
        Ok(a) => a,
        Err(e) => return (StatusCode::SERVICE_UNAVAILABLE, page("Alerts", Some(&user), false, &format!("<p class=\"error\">The audit database can't be read: {}</p>", esc(&e.to_string())))).into_response(),
    };
    let alerts: Vec<Alert> = alerts
        .into_iter()
        .filter(|a| match f.state.as_str() {
            "new" => a.handled.is_none(),
            "handled" => a.handled.is_some(),
            _ => true,
        })
        .filter(|a| f.coworker.trim().is_empty() || a.coworkers.iter().any(|c| c == f.coworker.trim()))
        .collect();
    let sel = |v: &str, cur: &str| if v == cur { " selected" } else { "" };
    let mut body = format!(
        "<h1>Alerts</h1><p class=\"muted\">Repeated refused attempts by one person, and spikes across all coworkers (ADR 0013). This page refreshes every 15 seconds.</p>
         <form class=\"filters\" method=\"get\">
           <label>State<select name=\"state\"><option value=\"\">all</option><option value=\"new\"{}>new</option><option value=\"handled\"{}>handled</option></select></label>
           <label>Rule<select name=\"rule\"><option value=\"\">all</option><option value=\"repeat\"{}>repeat</option><option value=\"spike\"{}>spike</option></select></label>
           <label>Person<input name=\"person\" value=\"{}\" placeholder=\"lee.kowalski\"></label>
           <label>Coworker<input name=\"coworker\" value=\"{}\" placeholder=\"eng-api-gateway\"></label>
           <label>Since<select name=\"since\"><option value=\"1d\"{}>1 day</option><option value=\"7d\"{}>7 days</option><option value=\"30d\"{}>30 days</option><option value=\"all\"{}>all</option></select></label>
           <button>Filter</button></form>",
        sel("new", &f.state), sel("handled", &f.state), sel("repeat", &rule), sel("spike", &rule), esc(&person), esc(f.coworker.trim()),
        sel("1d", &f.since), sel("7d", if f.since.is_empty() { "7d" } else { &f.since }), sel("30d", &f.since), sel("all", &f.since)
    );
    if alerts.is_empty() {
        body.push_str("<p class=\"card\">No alerts match. When one person has 3 refused attempts within 24 hours, an alert appears here and in the admin channel.</p>");
    } else {
        body.push_str("<div class=\"wrap\"><table><thead><tr><th>Time</th><th>Rule</th><th>Person</th><th>Coworkers</th><th>Count</th><th>State</th><th></th></tr></thead><tbody>");
        for a in &alerts {
            let state = match &a.handled {
                Some((by, at, _)) => format!("<span class=\"pill handled\">handled</span> <span class=\"muted\">by @{} · {}</span>", esc(by), esc(at)),
                None => "<span class=\"pill new\">new</span>".into(),
            };
            body.push_str(&format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{state}</td><td><a href=\"/alerts/{}\">Open</a></td></tr>",
                esc(&a.sent.ts),
                opt(&a.sent.tool_or_rule),
                a.sent.resource_id.as_deref().map(|p| format!("@{}", esc(p))).unwrap_or_else(|| "everyone".into()),
                esc(&a.coworkers.join(", ")),
                a.sent.detail["count"],
                esc(&a.sent.event_id)
            ));
        }
        body.push_str("</tbody></table></div>");
    }
    page("Alerts", Some(&user), true, &body).into_response()
}

// ---- detail --------------------------------------------------------------------------------

async fn detail(State(app): State<Arc<App>>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    let Some(user) = admin(&app, &headers).await else { return to_login() };
    let alert = match load_alerts(&app, "AND event_id::text = $1", &[&id]).await {
        Ok(mut a) if !a.is_empty() => a.remove(0),
        Ok(_) => return (StatusCode::NOT_FOUND, page("Not found", Some(&user), false, "<p>No such alert.</p>")).into_response(),
        Err(e) => return (StatusCode::SERVICE_UNAVAILABLE, page("Alert", Some(&user), false, &format!("<p class=\"error\">{}</p>", esc(&e.to_string())))).into_response(),
    };
    // Who looked at whose refusals (ADR 0014).
    let mut viewed = AuditEvent::new("auditor", "alert_viewed");
    viewed.requester = Some(user.clone());
    viewed.resource_system = Some("alert".into());
    viewed.resource_id = Some(id.clone());
    viewed.outcome = Some("viewed".into());
    if let Err(e) = audit::publish(viewed).await {
        return (StatusCode::SERVICE_UNAVAILABLE, page("Alert", Some(&user), false, &format!("<p class=\"error\">Not shown: the view can't be recorded ({}).</p>", esc(&e.to_string())))).into_response();
    }
    let ids: Vec<String> = alert.sent.detail["events"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
    let events: Vec<Row2> = app
        .reader
        .query(&format!("SELECT {COLUMNS} FROM audit.event WHERE event_id::text = ANY($1) ORDER BY ts"), &[&ids])
        .await
        .map(|r| r.iter().map(row).collect())
        .unwrap_or_default();
    let person = alert.sent.resource_id.clone();
    let mut body = format!(
        "<p><a href=\"/alerts\">← All alerts</a></p><h1>{} alert{}</h1><p class=\"muted\">{} · {} events · <code>{}</code></p>",
        opt(&alert.sent.tool_or_rule),
        person.as_deref().map(|p| format!(": @{}", esc(p))).unwrap_or_default(),
        esc(&alert.sent.ts),
        alert.sent.detail["count"],
        esc(&id)
    );
    match &alert.handled {
        Some((by, at, note)) => body.push_str(&format!(
            "<p class=\"card\"><span class=\"pill handled\">handled</span> by @{} at {}{}</p>",
            esc(by),
            esc(at),
            if note.is_empty() { String::new() } else { format!(": “{}”", esc(note)) }
        )),
        None => body.push_str(&format!(
            "<form method=\"post\" action=\"/alerts/{}/handled\" class=\"card filters\"><span class=\"pill new\">new</span><label style=\"flex:1;min-width:220px\">Note (optional)<input name=\"note\" maxlength=\"300\" placeholder=\"Talked to them; honest questions\"></label><button class=\"primary\">Mark handled</button></form>",
            esc(&id)
        )),
    }
    body.push_str("<h2>The events behind it</h2><p class=\"muted\">No question text or tool results are stored. To see what happened in a run, open its trace (Langfuse, under its own access rules).</p><div class=\"wrap\"><table><thead><tr><th>Time</th><th>Event</th><th>Coworker</th><th>Rule or tool</th><th>Resource</th><th>Outcome</th><th>Reason</th><th>Trace</th></tr></thead><tbody>");
    for e in &events {
        let trace = e.trace_id.as_deref().map(|t| format!("<a href=\"{}/traces/{}\" target=\"_blank\" rel=\"noopener\">open</a>", esc(&app.langfuse), esc(t))).unwrap_or_else(|| "—".into());
        let resource = match (&e.resource_system, &e.resource_id) {
            (Some(s), Some(r)) => format!("{}: {}", esc(s), esc(r)),
            (_, Some(r)) => esc(r),
            _ => {
                // A guard verdict names what it found (channels, patterns), never the text.
                let named: Vec<String> = ["channels", "patterns", "kinds"]
                    .iter()
                    .filter_map(|k| e.detail[*k].as_array().map(|a| format!("{k}: {}", a.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(", "))))
                    .collect();
                let place = e.audience.as_deref().map(|a| format!("in {}", esc(a))).unwrap_or_else(|| "—".into());
                if named.is_empty() { place } else { format!("{} · {place}", esc(&named.join(" · "))) }
            }
        };
        body.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{resource}</td><td>{}</td><td>{}</td><td>{trace}</td></tr>",
            esc(&e.ts),
            esc(&e.event),
            opt(&e.coworker),
            opt(&e.tool_or_rule),
            opt(&e.outcome),
            opt(&e.reason)
        ));
    }
    body.push_str("</tbody></table></div>");
    if let Some(p) = &person {
        if let Ok(others) = load_alerts(&app, "AND resource_id = $1 AND event_id::text <> $2", &[p, &id]).await {
            body.push_str(&format!("<h2>Other alerts about @{}</h2>", esc(p)));
            if others.is_empty() {
                body.push_str("<p class=\"muted\">None.</p>");
            } else {
                body.push_str("<ul>");
                for o in others {
                    body.push_str(&format!("<li><a href=\"/alerts/{}\">{}</a> · {} · {}</li>", esc(&o.sent.event_id), esc(&o.sent.ts), opt(&o.sent.tool_or_rule), if o.handled.is_some() { "handled" } else { "new" }));
                }
                body.push_str("</ul>");
            }
        }
    }
    body.push_str(&format!(
        "<h2>Query it yourself</h2><pre><code>cargo xtask audit{}</code></pre>",
        person.as_deref().map(|p| format!(" --requester {} --since 1d", esc(p))).unwrap_or_else(|| " --since 1d".into())
    ));
    page("Alert", Some(&user), false, &body).into_response()
}

#[derive(Deserialize)]
struct HandledForm {
    #[serde(default)]
    note: String,
}

async fn handled(State(app): State<Arc<App>>, headers: HeaderMap, Path(id): Path<String>, Form(f): Form<HandledForm>) -> Response {
    let Some(user) = admin(&app, &headers).await else { return to_login() };
    let mut ev = AuditEvent::new("auditor", "alert_handled");
    ev.requester = Some(user.clone());
    ev.resource_system = Some("alert".into());
    ev.resource_id = Some(id.clone());
    ev.outcome = Some("handled".into());
    ev.reason = Some(f.note.chars().take(300).collect());
    if let Err(e) = audit::publish(ev).await {
        return (StatusCode::SERVICE_UNAVAILABLE, page("Alert", Some(&user), false, &format!("<p class=\"error\">Not saved: {}</p>", esc(&e.to_string())))).into_response();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_passwords_are_checked_against_their_hash() {
        let salt = [7u8; 16];
        let spec = format!("admin:{}:{}", hex::encode(salt), hex::encode(hash_password("Foo-Admin-2026!", &salt)));
        let admins = parse_admins(&spec);
        let (s, h) = &admins["admin"];
        assert_eq!(&hash_password("Foo-Admin-2026!", s), h);
        assert_ne!(&hash_password("wrong", s), h);
    }

    #[test]
    fn html_is_escaped() {
        assert_eq!(esc("<script>\"x\"</script>"), "&lt;script&gt;&quot;x&quot;&lt;/script&gt;");
    }
}
