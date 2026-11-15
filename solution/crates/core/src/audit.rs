//! Audit events (ADR 0013, docs/tickets/P3.1-01): who asked which coworker to do what, what was
//! refused and why. Every service publishes them to the JetStream stream `AUDIT`; the `auditor`
//! stores them in an append-only Postgres table.
//!
//! **No content:** never question text, tool results, flagged text or free-text arguments. Only
//! who, what, which resource, the outcome and the reason. [`tool_detail`] turns tool arguments
//! into identifiers plus the length of any free text, and [`verdict_detail`] keeps only the
//! verdict fields that name things (rules, patterns, channels, source ids), never quotes.

use async_nats::jetstream::{self, stream};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::sync::OnceLock;
use std::time::Duration;

pub const STREAM: &str = "AUDIT";
/// `audit.<service>.<event>`
pub const SUBJECTS: &str = "audit.>";
/// The longest reason kept. Reasons are our own refusal messages; this only guards against a
/// message that quotes something long.
const MAX_REASON: usize = 300;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct AuditEvent {
    /// UUID v7 (time-ordered); also the NATS message id, so a retried publish is stored once.
    pub event_id: String,
    /// Milliseconds since the Unix epoch.
    pub ts_ms: i64,
    pub service: String,
    /// token_issued, token_refused, tool_call, tool_result, guard_verdict, intake_refused,
    /// intake_dropped, config_changed, alert_sent, alert_viewed, alert_handled
    pub event: String,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub trace_id: Option<String>,
    #[serde(default)]
    pub post_id: Option<String>,
    #[serde(default)]
    pub job_id: Option<String>,
    #[serde(default)]
    pub requester: Option<String>,
    #[serde(default)]
    pub coworker: Option<String>,
    #[serde(default)]
    pub config_version: Option<i32>,
    /// The channel the reply goes to, `dm`, or none.
    #[serde(default)]
    pub audience: Option<String>,
    /// A tool name (`search_docs`) or a guard rule (`G2 off_limits_mention`).
    #[serde(default)]
    pub tool_or_rule: Option<String>,
    #[serde(default)]
    pub resource_system: Option<String>,
    #[serde(default)]
    pub resource_id: Option<String>,
    /// allowed, refused, ok, rejected, invalid, flag, block, redact, correct, sent, viewed, handled
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    /// Structured extras: stage, detector, score, argument lengths, source ids. Never text.
    #[serde(default)]
    pub detail: Value,
}

impl AuditEvent {
    pub fn new(service: &str, event: &str) -> Self {
        AuditEvent {
            event_id: uuid::Uuid::now_v7().to_string(),
            ts_ms: now_ms(),
            service: service.into(),
            event: event.into(),
            detail: json!({}),
            ..Default::default()
        }
    }

    pub fn subject(&self) -> String {
        format!("audit.{}.{}", self.service, self.event)
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// The trace id from a W3C traceparent (`00-<trace>-<span>-01`).
pub fn trace_id_of(traceparent: Option<&str>) -> Option<String> {
    traceparent?.split('-').nth(1).filter(|t| t.len() == 32).map(str::to_string)
}

/// Arguments whose values are identifiers (kept); any other string argument is free text and only
/// its length is kept (`<name>_len`).
const ID_ARGUMENTS: &[&str] = &["repo", "service", "path", "project", "status", "id", "page_id", "channel", "post_id", "username", "group_by", "created_within_days"];

/// A tool call's arguments, without free text: identifiers as they are, other strings as lengths.
pub fn tool_detail(args: &Value) -> Value {
    let mut out = Map::new();
    if let Value::Object(m) = args {
        for (k, v) in m {
            match v {
                Value::String(s) if !ID_ARGUMENTS.contains(&k.as_str()) => {
                    out.insert(format!("{k}_len"), json!(s.chars().count()));
                }
                Value::String(s) => {
                    out.insert(k.clone(), json!(s.chars().take(200).collect::<String>()));
                }
                Value::Number(_) | Value::Bool(_) => {
                    out.insert(k.clone(), v.clone());
                }
                _ => {
                    out.insert(format!("{k}_kind"), json!(if v.is_array() { "list" } else { "object" }));
                }
            }
        }
    }
    Value::Object(out)
}

/// The identifier an audit row is about, from a tool's arguments (a channel, repo, page, ticket).
pub fn resource_of(args: &Value) -> Option<String> {
    ["channel", "repo", "page_id", "id", "project", "service", "post_id"]
        .iter()
        .find_map(|k| args.get(*k).and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string()))))
}

/// Verdict fields that only name things. Everything else (a quote, a problem description) is dropped.
const VERDICT_KEYS: &[&str] = &["stage", "detector", "action", "score", "channels", "patterns", "kinds", "tool", "sources"];

pub fn verdict_detail(verdict: &Value) -> Value {
    let mut out = Map::new();
    if let Value::Object(m) = verdict {
        for k in VERDICT_KEYS {
            if let Some(v) = m.get(*k) {
                out.insert((*k).to_string(), v.clone());
            }
        }
    }
    Value::Object(out)
}

static PUBLISHER: OnceLock<Option<jetstream::Context>> = OnceLock::new();

/// Turns publishing on for this process. Without it (no NATS: unit tests, a bare `cargo run`)
/// [`publish`] does nothing and returns Ok, and the service says so once at start.
pub fn init(js: Option<jetstream::Context>) {
    if js.is_none() {
        tracing::warn!("audit events are off: no NATS (ADR 0013)");
    }
    let _ = PUBLISHER.set(js);
}

pub fn enabled() -> bool {
    PUBLISHER.get().is_some_and(|p| p.is_some())
}

#[derive(Debug)]
pub struct AuditUnavailable(pub String);

impl std::fmt::Display for AuditUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the audit log is unavailable: {}", self.0)
    }
}

impl std::error::Error for AuditUnavailable {}

/// Publishes one event and waits until JetStream has stored it. Err: not stored, so a caller
/// that must fail closed (the gateway, ADR 0013) refuses what it was about to do.
pub async fn publish(mut ev: AuditEvent) -> Result<(), AuditUnavailable> {
    let Some(Some(js)) = PUBLISHER.get() else { return Ok(()) };
    if let Some(r) = &ev.reason
        && r.chars().count() > MAX_REASON
    {
        ev.reason = Some(r.chars().take(MAX_REASON).collect::<String>() + "…");
    }
    let mut headers = async_nats::HeaderMap::new();
    headers.insert("Nats-Msg-Id", ev.event_id.as_str());
    let payload = serde_json::to_vec(&ev).map_err(|e| AuditUnavailable(e.to_string()))?;
    let sent = async {
        let ack = js.publish_with_headers(ev.subject(), headers, payload.into()).await.map_err(|e| AuditUnavailable(e.to_string()))?;
        ack.await.map_err(|e| AuditUnavailable(e.to_string()))
    };
    match tokio::time::timeout(Duration::from_secs(3), sent).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(AuditUnavailable("no confirmation within 3 s".into())),
    }
}

/// Publishes and only logs a failure: for events that inform but don't gate an action.
pub async fn publish_logged(ev: AuditEvent) {
    let what = format!("{}.{}", ev.service, ev.event);
    if let Err(e) = publish(ev).await {
        tracing::warn!(event = %what, error = %e, "couldn't store an audit event");
    }
}

/// The `AUDIT` stream (ADR 0013): kept 7 days as a buffer in front of Postgres; no deletes or
/// purges; a full stream refuses new events instead of dropping old ones. Idempotent.
pub async fn setup(js: &jetstream::Context) -> anyhow::Result<()> {
    let cfg = stream::Config {
        name: STREAM.into(),
        subjects: vec![SUBJECTS.into()],
        retention: stream::RetentionPolicy::Limits,
        storage: stream::StorageType::File,
        max_age: Duration::from_secs(7 * 24 * 3600),
        discard: stream::DiscardPolicy::New,
        deny_delete: true,
        deny_purge: true,
        duplicate_window: Duration::from_secs(2 * 3600),
        ..Default::default()
    };
    js.get_or_create_stream(cfg).await.map_err(|e| anyhow::anyhow!("stream {STREAM}: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_text_arguments_become_lengths() {
        let d = tool_detail(&json!({ "query": "who owns the payroll export for Lee?", "project": "eng", "subject_contains": "SSO", "created_within_days": 7 }));
        assert_eq!(d, json!({ "query_len": 36, "project": "eng", "subject_contains_len": 3, "created_within_days": 7 }));
        assert!(!d.to_string().contains("payroll"));
        assert_eq!(resource_of(&json!({ "channel": "payroll", "limit": 5 })), Some("payroll".into()));
        assert_eq!(resource_of(&json!({ "id": 42 })), Some("42".into()));
    }

    #[test]
    fn verdicts_keep_names_never_quotes() {
        let v = json!({ "stage": "G5", "rule": "instruction_disclosure", "detector": "regex", "action": "block", "problem": "summarises its instructions: \"my rules are…\"", "latency_ms": 3 });
        let d = verdict_detail(&v);
        assert_eq!(d, json!({ "stage": "G5", "detector": "regex", "action": "block" }));
    }

    #[test]
    fn an_event_round_trips_and_has_no_field_for_content() {
        let mut ev = AuditEvent::new("gateway", "tool_call");
        ev.requester = Some("lee.kowalski".into());
        ev.detail = tool_detail(&json!({ "query": "secret plans" }));
        let back: AuditEvent = serde_json::from_str(&serde_json::to_string(&ev).unwrap()).unwrap();
        assert_eq!(back, ev);
        assert_eq!(ev.subject(), "audit.gateway.tool_call");
        // The schema itself has nowhere to put a question, an answer or a tool result.
        let fields = serde_json::to_value(&ev).unwrap();
        for forbidden in ["question", "message", "text", "answer", "result", "content", "arguments"] {
            assert!(fields.get(forbidden).is_none(), "{forbidden}");
        }
        assert!(!fields.to_string().contains("secret plans"));
    }

    #[test]
    fn trace_ids_come_from_traceparents() {
        assert_eq!(trace_id_of(Some("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01")), Some("4bf92f3577b34da6a3ce929d0e0e4736".into()));
        assert_eq!(trace_id_of(Some("garbage")), None);
    }
}
