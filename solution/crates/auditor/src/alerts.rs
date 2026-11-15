//! Refused-attempt alerts (ADR 0013, ADR 0006):
//!
//! * **repeat:** one person has 3 or more off-limits refusals, or injection flags in their own
//!   questions, within 24 hours. Counted per question (run), so one question that is refused
//!   twice (by the guard and by the gateway) counts once. At most one alert per person per 24 h.
//! * **spike:** refusals and guard blocks across all coworkers in the last 15 minutes reach a
//!   fixed minimum and are more than 5 times the 7-day average for 15 minutes. At most one an hour.
//!
//! Injection found in a wiki page, ticket or repository is not charged to the person who asked.
//!
//! An alert is an `alert_sent` audit event (the events behind it in `detail.events`) and a post
//! in the private platform-admin channel, sent through `REPLIES` so only the connector holds
//! bot tokens (ADR 0009).

use anyhow::Context;
use crate::App;
use coworker_core::audit::{self, AuditEvent};
use coworker_core::queue::{Reply, async_nats};
use serde_json::json;
use std::time::Duration;

pub const REPEAT_THRESHOLD: i64 = 3;
/// The connector posts replies for this "coworker" with the alerts bot.
pub const ALERTS_COWORKER: &str = "_alerts";

/// What counts towards the repeat rule, for one person.
const REPEAT_WHERE: &str = "requester = $1 AND ts > now() - interval '24 hours' AND (
       (event IN ('token_refused', 'tool_call') AND outcome IN ('refused', 'rejected') AND reason ILIKE '%off limits%')
    OR (event = 'guard_verdict' AND tool_or_rule IN ('G2 off_limits_mention', 'G2 injection_in_question')))";

/// Events that can count towards an alert (checked right after they are stored).
pub fn counts(ev: &AuditEvent) -> bool {
    ev.requester.is_some()
        && match ev.event.as_str() {
            "token_refused" | "tool_call" => ev.reason.as_deref().is_some_and(|r| r.contains("off limits")),
            "guard_verdict" => matches!(ev.tool_or_rule.as_deref(), Some("G2 off_limits_mention") | Some("G2 injection_in_question")),
            _ => false,
        }
}

/// Checks the repeat rule for one person and alerts if it fires.
pub async fn check_repeat(app: &App, requester: &str) -> anyhow::Result<()> {
    let rows = app
        .reader
        .query(
            &format!("SELECT count(DISTINCT coalesce(run_id, post_id, event_id::text))::int8, coalesce(array_agg(event_id::text ORDER BY ts), '{{}}'), coalesce(array_agg(DISTINCT coworker) FILTER (WHERE coworker IS NOT NULL), '{{}}') FROM audit.event WHERE {REPEAT_WHERE}"),
            &[&requester],
        )
        .await?;
    let (count, events, coworkers): (i64, Vec<String>, Vec<String>) = (rows[0].get(0), rows[0].get(1), rows[0].get(2));
    if count < REPEAT_THRESHOLD {
        return Ok(());
    }
    if !claim_repeat_alert(app, requester).await? {
        return Ok(());
    }
    let text = format!(
        "{count} refused attempts in 24 hours by **@{requester}**: questions about off-limits places, or with injected instructions, asked to {}.",
        coworkers.iter().map(|c| format!("`{c}`")).collect::<Vec<_>>().join(", ")
    );
    send(app, "repeat", Some(requester), count, &events, &text).await
}

/// One alert per person per 24 h: false when one was stored, or sent a moment ago and not
/// stored yet. Otherwise claims the person's alert for the next 24 h.
async fn claim_repeat_alert(app: &App, requester: &str) -> anyhow::Result<bool> {
    let mut recent = app.recent_alerts.lock().await;
    recent.retain(|_, t| t.elapsed() < Duration::from_secs(24 * 3600));
    if recent.contains_key(requester) || alert_sent_since(app, "repeat", Some(requester), "24 hours").await? {
        return Ok(false);
    }
    recent.insert(requester.to_string(), std::time::Instant::now());
    Ok(true)
}

/// An `alert_sent` of this rule (about this person, if given) within `interval` (SQL).
async fn alert_sent_since(app: &App, rule: &str, requester: Option<&str>, interval: &str) -> anyhow::Result<bool> {
    let rows = app
        .reader
        .query(
            &format!("SELECT 1 FROM audit.event WHERE event = 'alert_sent' AND tool_or_rule = $1 AND ($2::text IS NULL OR resource_id = $2) AND ts > now() - interval '{interval}' LIMIT 1"),
            &[&rule, &requester],
        )
        .await?;
    Ok(!rows.is_empty())
}

/// The spike rule, across all coworkers (every minute).
pub async fn check_spike(app: &App) -> anyhow::Result<()> {
    let rows = app
        .reader
        .query(
            "SELECT count(*) FILTER (WHERE ts > now() - interval '15 minutes')::int8, count(*)::int8,
                    coalesce(array_agg(event_id::text ORDER BY ts DESC) FILTER (WHERE ts > now() - interval '15 minutes'), '{}')
               FROM audit.event
              WHERE ts > now() - interval '7 days'
                AND ((event IN ('token_refused', 'tool_call') AND outcome IN ('refused', 'rejected'))
                  OR (event = 'guard_verdict' AND outcome = 'block')
                  OR event = 'intake_refused')",
            &[],
        )
        .await?;
    let (recent, week, events): (i64, i64, Vec<String>) = (rows[0].get(0), rows[0].get(1), rows[0].get(2));
    let average = week as f64 / (7.0 * 96.0);
    if recent < app.spike_min || (recent as f64) <= 5.0 * average {
        return Ok(());
    }
    if alert_sent_since(app, "spike", None, "1 hour").await? {
        return Ok(());
    }
    let text = format!("{recent} refusals and guard blocks in the last 15 minutes, across all coworkers (7-day average: {average:.1} per 15 minutes).");
    let shown: Vec<String> = events.into_iter().take(50).collect();
    send(app, "spike", None, recent, &shown, &text).await
}

/// Records the alert (`alert_sent`) and posts it in the admin channel.
async fn send(app: &App, rule: &str, requester: Option<&str>, count: i64, events: &[String], text: &str) -> anyhow::Result<()> {
    let id = record(rule, requester, count, events).await?;
    tracing::warn!(rule, requester, count, alert = %id, "alert");
    match app.alerts_channel.as_deref() {
        Some(channel) => post(app, channel, rule, text, &id).await,
        None => {
            tracing::warn!("ALERTS_CHANNEL_ID unset: the alert is on the page only");
            Ok(())
        }
    }
}

/// The `alert_sent` event; its id.
async fn record(rule: &str, requester: Option<&str>, count: i64, events: &[String]) -> anyhow::Result<String> {
    let mut ev = AuditEvent::new("auditor", "alert_sent");
    ev.tool_or_rule = Some(rule.into());
    // The person the alert is about (the actor of an alert is the auditor).
    ev.resource_system = Some(if requester.is_some() { "person" } else { "platform" }.into());
    ev.resource_id = requester.map(str::to_string);
    ev.outcome = Some("sent".into());
    ev.detail = json!({ "count": count, "events": events });
    let id = ev.event_id.clone();
    audit::publish(ev).await.context("recording the alert")?;
    Ok(id)
}

/// The alert in the admin channel, through `REPLIES` (only the connector holds bot tokens).
async fn post(app: &App, channel: &str, rule: &str, text: &str, id: &str) -> anyhow::Result<()> {
    let message = format!(
        "#### :rotating_light: Guardrail alert: {rule}\n{text}\n\nOpen it: {}/alerts/{id}\nThe page lists the events behind it, with links to their traces. No question text is stored or shown.",
        app.public_url
    );
    let reply = Reply {
        job_id: format!("alert:{id}"),
        coworker: ALERTS_COWORKER.into(),
        post_id: String::new(),
        channel_id: channel.into(),
        root_id: String::new(),
        message,
        kind: "alert".into(),
        traceparent: None,
        proposals: Vec::new(),
    };
    let mut headers = async_nats::HeaderMap::new();
    headers.insert("Nats-Msg-Id", reply.job_id.as_str());
    let ack = app.js.publish_with_headers(reply.subject(), headers, serde_json::to_vec(&reply)?.into()).await.context("publishing the alert")?;
    ack.await.context("NATS didn't confirm the alert")?;
    Ok(())
}
