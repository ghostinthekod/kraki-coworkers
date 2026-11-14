//! coworker-auditor (ADR 0013, 0014; docs/tickets/P3.1-01, P3.1-02).
//!
//! 1. Store: a durable consumer on the stream `AUDIT` inserts each event into `audit.event`
//!    (as audit_writer, INSERT only) and acknowledges it only after Postgres has it. While
//!    Postgres is down, events wait in the stream (kept 7 days).
//! 2. Alerts: after each event that can count, and once a minute, the repeat and spike rules.
//! 3. Partitions: this month's and next month's exist; older than 24 months are dropped.
//! 4. The alerts page for platform admins (web.rs).
//!
//! One active instance (a lease in NATS KV, like the connector); a second one waits.

mod alerts;
mod store;
mod web;

use coworker_core::audit::{self, AuditEvent};
use coworker_core::queue::{self, async_nats};
use futures::StreamExt;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, RwLock};

pub struct App {
    writer: store::Db,
    reader: store::Db,
    js: async_nats::jetstream::Context,
    /// Repeat alerts sent recently (person -> when), so one isn't sent twice before it is stored.
    recent_alerts: Mutex<HashMap<String, Instant>>,
    /// The private platform-admin channel (cargo xtask bootstrap).
    alerts_channel: Option<String>,
    /// Where admins open the page, e.g. http://localhost:8096.
    public_url: String,
    /// Langfuse project URL for trace links.
    langfuse: String,
    spike_min: i64,
    admins: HashMap<String, (Vec<u8>, Vec<u8>)>,
    sessions: RwLock<HashMap<String, (String, Instant)>>,
}

const CONSUMER: &str = "auditor";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let telemetry = coworker_core::telemetry::init("coworker-auditor")?;
    let need = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty()).ok_or_else(|| anyhow::anyhow!("{k} is required (cargo xtask bootstrap)"));
    let js = queue::connect().await?;
    queue::setup(&js).await?;
    audit::init(Some(js.clone()));
    let admins = web::parse_admins(&std::env::var("AUDITOR_ADMINS").unwrap_or_default());
    if admins.is_empty() {
        tracing::warn!("AUDITOR_ADMINS is empty: nobody can sign in to the alerts page");
    }
    let app = Arc::new(App {
        writer: store::Db::new("audit_writer", need("AUDIT_WRITER_URL")?),
        reader: store::Db::new("audit_reader", need("AUDIT_READER_URL")?),
        js: js.clone(),
        recent_alerts: Mutex::new(HashMap::new()),
        alerts_channel: std::env::var("ALERTS_CHANNEL_ID").ok().filter(|c| !c.is_empty()),
        public_url: std::env::var("AUDITOR_PUBLIC_URL").unwrap_or_else(|_| "http://localhost:8096".into()).trim_end_matches('/').to_string(),
        langfuse: std::env::var("LANGFUSE_PROJECT_URL").unwrap_or_else(|_| "http://localhost:3100/project/foo-coworkers".into()).trim_end_matches('/').to_string(),
        spike_min: std::env::var("SPIKE_MIN").ok().and_then(|v| v.parse().ok()).unwrap_or(20),
        admins,
        sessions: RwLock::new(HashMap::new()),
    });

    // The page serves from every instance; storing and alerting only from the active one.
    {
        let app = app.clone();
        tokio::spawn(async move {
            let addr = std::env::var("LISTEN_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into());
            let listener = tokio::net::TcpListener::bind(&addr).await.expect("bind the alerts page");
            tracing::info!(%addr, "alerts page listening");
            let _ = axum::serve(listener, web::router(app)).await;
        });
    }

    let lease = js.get_key_value(queue::AUDITOR_LEASE).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    let me = uuid::Uuid::new_v4().simple().to_string();
    let mut revision = loop {
        match lease.create("active", me.clone().into()).await {
            Ok(rev) => break rev,
            Err(_) => {
                tracing::info!("another auditor is active; waiting as the standby");
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    };
    tracing::info!(instance = %me, "auditor active");
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            match lease.update("active", me.clone().into(), revision).await {
                Ok(rev) => revision = rev,
                Err(e) => {
                    tracing::error!(error = %e, "lost the auditor lease; exiting");
                    std::process::exit(1);
                }
            }
        }
    });

    // Partitions and the spike rule.
    {
        let app = app.clone();
        tokio::spawn(async move {
            let mut last_partitions: Option<Instant> = None;
            loop {
                if last_partitions.is_none_or(|t| t.elapsed() > Duration::from_secs(6 * 3600)) {
                    match store::ensure_partitions(&app.writer).await {
                        Ok(()) => last_partitions = Some(Instant::now()),
                        Err(e) => tracing::warn!(error = %e, "couldn't check the partitions; retrying in a minute"),
                    }
                }
                if let Err(e) = alerts::check_spike(&app).await {
                    tracing::warn!(error = %e, "spike check failed");
                }
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
        });
    }

    let result = tokio::select! {
        r = consume(app.clone()) => r,
        _ = tokio::signal::ctrl_c() => Ok(()),
    };
    if let Some(p) = telemetry {
        let _ = p.shutdown();
    }
    result
}

/// Stores every event from `AUDIT`; acknowledges only what Postgres has.
async fn consume(app: Arc<App>) -> anyhow::Result<()> {
    use async_nats::jetstream::{AckKind, consumer::pull};
    let stream = app.js.get_stream(audit::STREAM).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    let consumer = stream
        .get_or_create_consumer::<pull::Config>(CONSUMER, pull::Config { durable_name: Some(CONSUMER.into()), ack_wait: Duration::from_secs(30), max_deliver: -1, ..Default::default() })
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut stored: u64 = 0;
    loop {
        let mut batch = match consumer.fetch().max_messages(100).expires(Duration::from_secs(5)).messages().await {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!(error = %e, "fetching from AUDIT failed; retrying");
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
        };
        while let Some(Ok(msg)) = batch.next().await {
            let Ok(ev) = serde_json::from_slice::<AuditEvent>(&msg.payload) else {
                tracing::error!("an audit message that isn't an event; dropped");
                let _ = msg.ack_with(AckKind::Term).await;
                continue;
            };
            match store::insert(&app.writer, &ev).await {
                Ok(_) => {
                    let _ = msg.ack().await;
                    stored += 1;
                    if stored % 100 == 1 {
                        tracing::info!(stored, "audit events stored");
                    }
                }
                Err(e) => {
                    // Postgres down, or a missing partition: the event waits in the stream.
                    tracing::warn!(error = %e, event = %ev.event, "couldn't store an audit event; it stays in AUDIT");
                    let _ = store::ensure_partitions(&app.writer).await;
                    let _ = msg.ack_with(AckKind::Nak(Some(Duration::from_secs(5)))).await;
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    continue;
                }
            }
            if alerts::counts(&ev) {
                if let Some(r) = &ev.requester {
                    if let Err(e) = alerts::check_repeat(&app, r).await {
                        tracing::warn!(error = %e, "repeat check failed");
                    }
                }
            }
        }
    }
}
