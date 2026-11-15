//! Mattermost connector (ADR 0003, 0009, docs/tickets/P3-01, P3-03). The platform's only link to
//! Mattermost, and the only service holding bot tokens.
//!
//! 1. Listen: one WebSocket per coworker bot ([`intake`]).
//! 2. Filter: mentions of the bot, DMs to it, replies in its threads; never bots, system posts or
//!    off-limits channels (ADR 0006; [`filter`]).
//! 3. Queue: one job per post on `runs.<coworker>.<source>`, message id `<post>:<coworker>`, so a
//!    repeat is dropped. Then ⏳ on the post, and the catch-up cursor moves (only after NATS
//!    confirmed the job; [`catch_up`]).
//! 4. Reply: answers from `REPLIES` go into the thread, ⏳ becomes ✅ ([`replies`]).
//! 5. Watch: a job still queued after 3 minutes gets one "I'm delayed" note.
//!    5b. Progress (ADR 0016, P3.2-02): the worker's steps become one progress post in the thread,
//!    edited as the run goes and deleted when the answer is posted ([`progress`]).
//! 6. Follow the configs (phase 4, ADR 0007, 0010): a coworker created in setup starts listening
//!    within seconds; a deleted one stops; a paused one answers mentions with a short note
//!    instead of creating jobs ([`bots`]).
//!
//! One instance is active (a 15-second lease in NATS KV, `coworker_core::lease`); a second one
//! waits as a standby.

mod bots;
mod catch_up;
mod filter;
mod intake;
mod mattermost;
mod progress;
mod replies;
mod settings;

use coworker_core::config_store::Configs;
use coworker_core::queue::{self, async_nats};
use mattermost::{Bot, Mattermost};
use settings::Settings;
use std::collections::HashMap;
use std::fmt::Display;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, RwLock};

struct Connector {
    mm: Mattermost,
    /// Where approval cards' buttons send their clicks (the gateway).
    approvals_url: String,
    js: async_nats::jetstream::Context,
    /// Plain NATS, for progress steps (ADR 0016).
    nats: async_nats::Client,
    status: async_nats::jetstream::kv::Store,
    cursors: async_nats::jetstream::kv::Store,
    configs: Configs,
    /// coworker id -> its bot, and the task listening on its WebSocket.
    bots: RwLock<HashMap<String, Listening>>,
    /// job id -> its progress post (P3.2-02).
    progress: Mutex<HashMap<String, progress::Shown>>,
}

/// A bot, and the task listening on its WebSocket.
struct Listening {
    bot: Arc<Bot>,
    task: tokio::task::JoinHandle<()>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let settings = Settings::from_env()?;
    let telemetry = coworker_core::telemetry::init(&settings.platform.telemetry)?;
    let c = Arc::new(Connector::connect(&settings).await?);
    c.clone().start_bots().await?;
    c.add_alerts_bot(settings.alerts_bot_token).await;
    tokio::spawn(c.clone().follow_configs());
    tokio::spawn(c.clone().post_replies());
    tokio::spawn(c.clone().watch_delays());
    tokio::spawn(c.clone().show_progress());

    let _ = tokio::signal::ctrl_c().await;
    if let Some(p) = telemetry {
        let _ = p.shutdown();
    }
    Ok(())
}

impl Connector {
    /// Connects to NATS (the queue, job status, cursors, configs, the audit stream) and becomes
    /// the active connector.
    async fn connect(settings: &Settings) -> anyhow::Result<Self> {
        let nats = queue::connect_client(settings.platform.nats_url()).await?;
        let js = async_nats::jetstream::new(nats.clone());
        queue::setup(&js, settings.platform.max_runs_in_flight).await?;
        let status = queue::bucket(&js, queue::JOB_STATUS).await?;
        let cursors = queue::bucket(&js, queue::CONNECTOR).await?;
        coworker_core::lease::hold(queue::bucket(&js, queue::CONNECTOR_LEASE).await?, "connector").await;
        let configs = Configs::open_reader(&js).await?;
        coworker_core::audit::init(Some(js.clone()));
        Ok(Connector {
            mm: Mattermost::new(settings.mattermost_url.clone())?,
            approvals_url: settings.approvals_url.clone(),
            js,
            nats,
            status,
            cursors,
            configs,
            bots: RwLock::new(HashMap::new()),
            progress: Mutex::new(HashMap::new()),
        })
    }

    async fn bot(&self, coworker: &str) -> Option<Arc<Bot>> {
        self.bots.read().await.get(coworker).map(|l| l.bot.clone())
    }
}

/// Retries `make` every two seconds until it works, logging each failure.
async fn until_ok<T, E: Display, Fut: Future<Output = Result<T, E>>>(what: &str, mut make: impl FnMut() -> Fut) -> T {
    loop {
        match make().await {
            Ok(v) => return v,
            Err(e) => {
                tracing::warn!(error = %e, "{what}; retrying");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
}
