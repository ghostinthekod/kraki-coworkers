//! `GET /alerts`: the list, with its filters.

use super::auth::{admin, to_login};
use super::{Alert, esc, load_alerts, opt, page, unavailable};
use crate::App;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use std::sync::Arc;

#[derive(Deserialize, Default)]
pub(super) struct Filters {
    #[serde(default)]
    pub(super) state: String,
    #[serde(default)]
    pub(super) rule: String,
    #[serde(default)]
    pub(super) person: String,
    #[serde(default)]
    pub(super) coworker: String,
    #[serde(default)]
    pub(super) since: String,
}

pub(super) async fn list(State(app): State<Arc<App>>, headers: HeaderMap, Query(f): Query<Filters>) -> Response {
    let Some(user) = admin(&app, &headers).await else { return to_login() };
    let alerts = match filtered_alerts(&app, &f).await {
        Ok(a) => a,
        Err(e) => return unavailable(&user, "Alerts", &format!("The audit database can't be read: {e}")),
    };
    let mut body = filter_form(&f);
    body.push_str(&alerts_table(&alerts));
    page("Alerts", Some(&user), true, &body).into_response()
}

/// Alerts matching the filters: rule, person and time in the query; state and coworker after.
pub(super) async fn filtered_alerts(app: &App, f: &Filters) -> anyhow::Result<Vec<Alert>> {
    let since_days: i32 = match f.since.as_str() {
        "1d" => 1,
        "30d" => 30,
        "all" => 3650,
        _ => 7,
    };
    let alerts = load_alerts(
        app,
        "AND ts > now() - make_interval(days => $1) AND ($2 = '' OR tool_or_rule = $2) AND ($3 = '' OR resource_id = $3)",
        &[&since_days, &f.rule(), &f.person()],
    )
    .await?;
    let coworker = f.coworker.trim();
    Ok(alerts
        .into_iter()
        .filter(|a| match f.state.as_str() {
            "new" => a.handled.is_none(),
            "handled" => a.handled.is_some(),
            _ => true,
        })
        .filter(|a| coworker.is_empty() || a.coworkers.iter().any(|c| c == coworker))
        .collect())
}

impl Filters {
    pub(super) fn rule(&self) -> String {
        self.rule.trim().to_string()
    }

    pub(super) fn person(&self) -> String {
        self.person.trim().trim_start_matches('@').to_string()
    }
}

pub(super) fn filter_form(f: &Filters) -> String {
    let sel = |v: &str, cur: &str| if v == cur { " selected" } else { "" };
    let (rule, since) = (f.rule(), if f.since.is_empty() { "7d" } else { &f.since });
    format!(
        "<h1>Alerts</h1><p class=\"muted\">Repeated refused attempts by one person, and spikes across all coworkers (ADR 0013). This page refreshes every 15 seconds.</p>
         <form class=\"filters\" method=\"get\">
           <label>State<select name=\"state\"><option value=\"\">all</option><option value=\"new\"{}>new</option><option value=\"handled\"{}>handled</option></select></label>
           <label>Rule<select name=\"rule\"><option value=\"\">all</option><option value=\"repeat\"{}>repeat</option><option value=\"spike\"{}>spike</option></select></label>
           <label>Person<input name=\"person\" value=\"{}\" placeholder=\"lee.kowalski\"></label>
           <label>Coworker<input name=\"coworker\" value=\"{}\" placeholder=\"eng-api-gateway\"></label>
           <label>Since<select name=\"since\"><option value=\"1d\"{}>1 day</option><option value=\"7d\"{}>7 days</option><option value=\"30d\"{}>30 days</option><option value=\"all\"{}>all</option></select></label>
           <button>Filter</button></form>",
        sel("new", &f.state),
        sel("handled", &f.state),
        sel("repeat", &rule),
        sel("spike", &rule),
        esc(&f.person()),
        esc(f.coworker.trim()),
        sel("1d", since),
        sel("7d", since),
        sel("30d", since),
        sel("all", since)
    )
}

pub(super) fn alerts_table(alerts: &[Alert]) -> String {
    if alerts.is_empty() {
        return "<p class=\"card\">No alerts match. When one person has 3 refused attempts within 24 hours, an alert appears here and in the admin channel.</p>".into();
    }
    let mut table = String::from("<div class=\"wrap\"><table><thead><tr><th>Time</th><th>Rule</th><th>Person</th><th>Coworkers</th><th>Count</th><th>State</th><th></th></tr></thead><tbody>");
    for a in alerts {
        let state = match &a.handled {
            Some((by, at, _)) => format!("<span class=\"pill handled\">handled</span> <span class=\"muted\">by @{} · {}</span>", esc(by), esc(at)),
            None => "<span class=\"pill new\">new</span>".into(),
        };
        table.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{state}</td><td><a href=\"/alerts/{}\">Open</a></td></tr>",
            esc(&a.sent.ts),
            opt(&a.sent.tool_or_rule),
            a.sent.resource_id.as_deref().map(|p| format!("@{}", esc(p))).unwrap_or_else(|| "everyone".into()),
            esc(&a.coworkers.join(", ")),
            a.sent.detail["count"],
            esc(&a.sent.event_id)
        ));
    }
    table.push_str("</tbody></table></div>");
    table
}

