//! Postgres: the writer connection inserts (audit_writer: INSERT only), the reader connection
//! answers the alert rules and the alerts page (audit_reader: SELECT only). Each reconnects on
//! the next use after an error.

use coworker_core::audit::AuditEvent;
use serde_json::Value;
use tokio::sync::Mutex;
use tokio_postgres::{Client, NoTls, Row};

pub struct Db {
    url: String,
    name: &'static str,
    client: Mutex<Option<Client>>,
}

impl Db {
    pub fn new(name: &'static str, url: String) -> Self {
        Db { url, name, client: Mutex::new(None) }
    }

    async fn client(&self) -> anyhow::Result<tokio::sync::MutexGuard<'_, Option<Client>>> {
        let mut guard = self.client.lock().await;
        if guard.as_ref().is_none_or(|c| c.is_closed()) {
            let (client, conn) = tokio_postgres::connect(&self.url, NoTls).await.map_err(|e| anyhow::anyhow!("{} connection: {e}", self.name))?;
            let name = self.name;
            tokio::spawn(async move {
                if let Err(e) = conn.await {
                    tracing::warn!(db = name, error = %e, "Postgres connection closed");
                }
            });
            *guard = Some(client);
        }
        Ok(guard)
    }

    pub async fn query(&self, sql: &str, params: &[&(dyn tokio_postgres::types::ToSql + Sync)]) -> anyhow::Result<Vec<Row>> {
        let guard = self.client().await?;
        let c = guard.as_ref().expect("connected");
        c.query(sql, params).await.map_err(|e| anyhow::anyhow!("{}: {e}", self.name))
    }

    pub async fn execute(&self, sql: &str, params: &[&(dyn tokio_postgres::types::ToSql + Sync)]) -> anyhow::Result<u64> {
        let guard = self.client().await?;
        let c = guard.as_ref().expect("connected");
        c.execute(sql, params).await.map_err(|e| anyhow::anyhow!("{}: {e}", self.name))
    }
}

/// Stores one event (a repeat delivery is ignored). Returns whether it was new.
pub async fn insert(db: &Db, ev: &AuditEvent) -> anyhow::Result<bool> {
    let n = db
        .execute(
            "INSERT INTO audit.event (event_id, ts, service, event, run_id, trace_id, post_id, job_id, requester, coworker,
                                      config_version, audience, tool_or_rule, resource_system, resource_id, outcome, reason, detail)
             VALUES (($1::text)::uuid, to_timestamp($2::float8 / 1000.0), $3, $4, $5, $6, $7, $8, $9, $10,
                     $11::int4, $12, $13, $14, $15, $16, $17, ($18::text)::jsonb)
             ON CONFLICT DO NOTHING",
            &[
                &ev.event_id,
                &(ev.ts_ms as f64),
                &ev.service,
                &ev.event,
                &ev.run_id,
                &ev.trace_id,
                &ev.post_id,
                &ev.job_id,
                &ev.requester,
                &ev.coworker,
                &ev.config_version,
                &ev.audience,
                &ev.tool_or_rule,
                &ev.resource_system,
                &ev.resource_id,
                &ev.outcome,
                &ev.reason,
                &ev.detail.to_string(),
            ],
        )
        .await?;
    Ok(n == 1)
}

/// This month's and next month's partitions; drops those older than 24 months (ADR 0013).
pub async fn ensure_partitions(db: &Db) -> anyhow::Result<()> {
    db.execute("SELECT audit.ensure_partitions()", &[]).await?;
    Ok(())
}

/// One event row as the page and the CLI show it.
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct Row2 {
    pub event_id: String,
    pub ts: String,
    pub service: String,
    pub event: String,
    pub run_id: Option<String>,
    pub trace_id: Option<String>,
    pub requester: Option<String>,
    pub coworker: Option<String>,
    pub audience: Option<String>,
    pub tool_or_rule: Option<String>,
    pub resource_system: Option<String>,
    pub resource_id: Option<String>,
    pub outcome: Option<String>,
    pub reason: Option<String>,
    pub detail: Value,
}

pub const COLUMNS: &str = "event_id::text, to_char(ts AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS') || ' UTC', service, event, run_id, trace_id,
                           requester, coworker, audience, tool_or_rule, resource_system, resource_id, outcome, reason, detail::text";

pub fn row(r: &Row) -> Row2 {
    Row2 {
        event_id: r.get(0),
        ts: r.get(1),
        service: r.get(2),
        event: r.get(3),
        run_id: r.get(4),
        trace_id: r.get(5),
        requester: r.get(6),
        coworker: r.get(7),
        audience: r.get(8),
        tool_or_rule: r.get(9),
        resource_system: r.get(10),
        resource_id: r.get(11),
        outcome: r.get(12),
        reason: r.get(13),
        detail: serde_json::from_str(&r.get::<_, String>(14)).unwrap_or(Value::Null),
    }
}
