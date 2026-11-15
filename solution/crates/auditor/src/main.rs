//! coworker-auditor (ADR 0013, 0014; docs/tickets/P3.1-01, P3.1-02).
//!
//! 1. Store: a durable consumer on the stream `AUDIT` inserts each event into `audit.event`
//!    (as audit_writer, INSERT only) and acknowledges it only after Postgres has it. While
//!    Postgres is down, events wait in the stream (kept 7 days).
//! 2. Alerts: after each event that can count, and once a minute, the repeat and spike rules.
//! 3. Partitions: this month's and next month's exist; older than 24 months are dropped.
//! 4. The alerts page for platform admins (web.rs).
//!
//! One active instance (a lease in NATS KV, `coworker_core::lease`); a second one waits.

mod alerts;
mod consume;
mod settings;
mod store;
mod web;

use coworker_core::audit::{self};
use coworker_core::queue::{self, async_nats};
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

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let settings = settings::Settings::from_env()?;
    let telemetry = coworker_core::telemetry::init(&settings.platform.telemetry)?;
    let js = queue::connect(settings.platform.nats_url()).await?;
    queue::setup(&js, settings.platform.max_runs_in_flight).await?;
    audit::init(Some(js.clone()));
    let addr = settings.listen_addr.clone();
    let app = Arc::new(App::new(settings, js.clone()));
    // The page serves from every instance; storing and alerting only from the active one.
    tokio::spawn(serve_page(app.clone(), addr));
    coworker_core::lease::hold(queue::bucket(&js, queue::AUDITOR_LEASE).await?, "auditor").await;
    tokio::spawn(maintain(app.clone()));
    let result = tokio::select! {
        r = consume::run(app.clone()) => r,
        _ = tokio::signal::ctrl_c() => Ok(()),
    };
    if let Some(p) = telemetry {
        let _ = p.shutdown();
    }
    result
}

impl App {
    fn new(settings: settings::Settings, js: async_nats::jetstream::Context) -> Self {
        let admins = web::parse_admins(&settings.admins);
        if admins.is_empty() {
            tracing::warn!("AUDITOR_ADMINS is empty: nobody can sign in to the alerts page");
        }
        App {
            writer: store::Db::new("audit_writer", settings.writer_url),
            reader: store::Db::new("audit_reader", settings.reader_url),
            js,
            recent_alerts: Mutex::new(HashMap::new()),
            alerts_channel: settings.alerts_channel,
            public_url: settings.public_url,
            langfuse: settings.langfuse,
            spike_min: settings.spike_min,
            admins,
            sessions: RwLock::new(HashMap::new()),
        }
    }
}

async fn serve_page(app: Arc<App>, addr: String) {
    let listener = tokio::net::TcpListener::bind(&addr).await.expect("bind the alerts page");
    tracing::info!(%addr, "alerts page listening");
    let _ = axum::serve(listener, web::router(app)).await;
}

/// Every minute: the spike rule, and every 6 hours the partitions.
async fn maintain(app: Arc<App>) {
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
}
