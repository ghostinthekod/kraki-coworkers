//! Mattermost connector (ADR 0003, 0009, docs/tickets/P3-01, P3-03). The platform's only link to
//! Mattermost, and the only service holding bot tokens.
//!
//! 1. Listen: one WebSocket per coworker bot.
//! 2. Filter: mentions of the bot, DMs to it, replies in its threads; never bots, system posts or
//!    off-limits channels (ADR 0006).
//! 3. Queue: one job per post on `runs.<coworker>.<source>`, message id `<post>:<coworker>`, so a
//!    repeat is dropped. Then ⏳ on the post, and the catch-up cursor moves (only after NATS
//!    confirmed the job).
//! 4. Reply: answers from `REPLIES` go into the thread, ⏳ becomes ✅.
//! 5. Watch: a job still queued after 3 minutes gets one "I'm delayed" note.
//! 5b. Progress (ADR 0016, P3.2-02): the worker's steps become one progress post in the thread,
//!    edited as the run goes and deleted when the answer is posted (see `progress`).
//! 6. Follow the configs (phase 4, ADR 0007, 0010): a coworker created in setup starts listening
//!    within seconds; a deleted one stops; a paused one answers mentions with a short note
//!    instead of creating jobs.
//!
//! One instance is active (a 15-second lease in NATS KV); a second one waits as a standby.

mod progress;

use coworker_core::config::{CoworkerConfig, Status};
use coworker_core::config_store::{self, Configs};
use coworker_core::queue::{self, Job, JobStatus, Reply, async_nats};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tracing::Instrument;
use tracing_opentelemetry::OpenTelemetrySpanExt;

const HOURGLASS: &str = "hourglass_flowing_sand";
/// How long after queueing the job ⏳ is added (see queue_job).
const HOURGLASS_DELAY: Duration = Duration::from_millis(1500);
/// The "coworker" whose replies are the auditor's alerts.
const ALERTS: &str = "_alerts";
const DONE: &str = "white_check_mark";

struct Bot {
    coworker: String,
    token: String,
    user_id: String,
    username: String,
}

struct Connector {
    http: reqwest::Client,
    /// Mattermost base URL, e.g. http://mattermost:8065
    mm: String,
    js: async_nats::jetstream::Context,
    /// Plain NATS, for progress steps (ADR 0016).
    nats: async_nats::Client,
    status: async_nats::jetstream::kv::Store,
    cursors: async_nats::jetstream::kv::Store,
    configs: Configs,
    /// coworker id -> its bot, and the task listening on its WebSocket.
    bots: RwLock<HashMap<String, (Arc<Bot>, tokio::task::JoinHandle<()>)>>,
    /// job id -> its progress post (P3.2-02).
    progress: tokio::sync::Mutex<HashMap<String, progress::Shown>>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let telemetry = coworker_core::telemetry::init("coworker-connector")?;
    let mm = std::env::var("MATTERMOST_URL").unwrap_or_else(|_| "http://mattermost:8065".into()).trim_end_matches('/').to_string();
    let http = reqwest::Client::builder().timeout(Duration::from_secs(30)).build()?;

    let nats = queue::connect_client().await?;
    let js = async_nats::jetstream::new(nats.clone());
    queue::setup(&js).await?;
    let kv = |b: &'static str| {
        let js = js.clone();
        async move { js.get_key_value(b).await.map_err(|e| anyhow::anyhow!("bucket {b}: {e}")) }
    };
    let status = kv(queue::JOB_STATUS).await?;
    let cursors = kv(queue::CONNECTOR).await?;
    let lease = kv(queue::CONNECTOR_LEASE).await?;
    let configs = Configs::open(&js).await?;
    coworker_core::audit::init(Some(js.clone()));

    // Only one connector is active: take the lease, or wait as the standby until it expires.
    let me = uuid::Uuid::new_v4().simple().to_string();
    let mut revision = loop {
        match lease.create("active", me.clone().into()).await {
            Ok(rev) => break rev,
            Err(_) => {
                tracing::info!("another connector is active; waiting as the standby");
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    };
    tracing::info!(instance = %me, "connector active");
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            match lease.update("active", me.clone().into(), revision).await {
                Ok(rev) => revision = rev,
                Err(e) => {
                    // Someone else holds it now (we were paused too long): stop, so two never run.
                    tracing::error!(error = %e, "lost the connector lease; exiting");
                    std::process::exit(1);
                }
            }
        }
    });

    let c = Arc::new(Connector { http, mm, js, nats, status, cursors, configs, bots: RwLock::new(HashMap::new()), progress: tokio::sync::Mutex::new(HashMap::new()) });
    // Every coworker with a bot that isn't deleted, then follow changes (setup, pause, delete).
    for cfg in c.configs.list().await? {
        c.clone().apply(cfg).await;
    }
    if c.bots.read().await.is_empty() {
        tracing::warn!("no coworker bots yet; waiting for one to be created (/kraki create or cargo xtask bootstrap)");
    }
    // The alerts bot (ADR 0013): posts the auditor's alerts in the private admin channel. It
    // listens to nothing, so it gets no WebSocket.
    match std::env::var("ALERTS_BOT_TOKEN").ok().filter(|t| !t.is_empty()) {
        Some(token) => match wait_for_me(&c.http, &c.mm, &token).await {
            Ok(me) => {
                let bot = Arc::new(Bot { coworker: ALERTS.into(), token, user_id: me["id"].as_str().unwrap_or_default().into(), username: me["username"].as_str().unwrap_or_default().into() });
                c.bots.write().await.insert(ALERTS.into(), (bot, tokio::spawn(async {})));
                tracing::info!("the alerts bot is ready");
            }
            Err(e) => tracing::warn!(error = %e, "the alerts bot's token doesn't work; alerts are on the auditor's page only"),
        },
        None => tracing::warn!("ALERTS_BOT_TOKEN unset: alerts are on the auditor's page only"),
    }
    {
        let c = c.clone();
        tokio::spawn(async move { c.follow_configs().await });
    }
    {
        let c = c.clone();
        tokio::spawn(async move { c.post_replies().await });
    }
    {
        let c = c.clone();
        tokio::spawn(async move { c.watch_delays().await });
    }
    {
        let c = c.clone();
        tokio::spawn(async move { c.show_progress().await });
    }

    let _ = tokio::signal::ctrl_c().await;
    if let Some(p) = telemetry {
        let _ = p.shutdown();
    }
    Ok(())
}

/// GET /users/me with the bot's token, waiting for Mattermost to come up.
async fn wait_for_me(http: &reqwest::Client, mm: &str, token: &str) -> anyhow::Result<Value> {
    for attempt in 0..30 {
        match http.get(format!("{mm}/api/v4/users/me")).bearer_auth(token).send().await {
            Ok(r) if r.status().is_success() => return Ok(r.json().await?),
            Ok(r) if r.status().as_u16() == 401 => anyhow::bail!("the bot token was refused (401)"),
            _ => {
                tracing::info!(attempt, "waiting for Mattermost");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
    anyhow::bail!("Mattermost did not answer")
}

/// What a paused coworker says when mentioned.
fn paused_note(cfg: &CoworkerConfig) -> String {
    let who = cfg.owner.as_deref().map(|o| format!("@{o}")).unwrap_or_else(|| format!("A channel admin of ~{}", cfg.home_channel));
    format!("I'm paused at the moment, so I can't answer. {who} can resume me with `/kraki resume {}`.", cfg.id)
}

/// `@bot` as a whole word.
fn mentions(text: &str, bot: &str) -> bool {
    let lower = text.to_lowercase();
    let needle = format!("@{}", bot.to_lowercase());
    lower.match_indices(&needle).any(|(i, _)| !lower[i + needle.len()..].chars().next().is_some_and(|c| c.is_alphanumeric() || "._-".contains(c)))
}

/// Which kind of job a post is for this bot, if any (the filter; pure so it is unit-tested).
/// ADR 0012: in a channel only a post that @mentions the bot is a job, thread replies included;
/// in a DM with the bot every post is. A mention inside a thread is still answered in the thread.
fn source_of(post: &Value, channel_name: &str, channel_type: &str, bot_id: &str, bot_name: &str, mentioned_ids: &[String]) -> Option<&'static str> {
    let s = |k: &str| post[k].as_str().unwrap_or_default();
    if s("user_id") == bot_id || !s("type").is_empty() {
        return None;
    }
    let from_bot = post["props"]["from_bot"].as_str() == Some("true") || post["props"]["from_bot"].as_bool() == Some(true);
    if from_bot {
        return None;
    }
    if channel_type != "D" && coworker_core::offlimits::mattermost_channel(channel_name) {
        return None;
    }
    if channel_type == "D" {
        return Some("dm");
    }
    if mentioned_ids.iter().any(|m| m == bot_id) || mentions(s("message"), bot_name) {
        return Some("mention");
    }
    None
}

impl Connector {
    async fn bot(&self, coworker: &str) -> Option<Arc<Bot>> {
        self.bots.read().await.get(coworker).map(|(b, _)| b.clone())
    }

    /// Starts or stops a coworker's bot to match its current config.
    async fn apply(self: Arc<Self>, cfg: CoworkerConfig) {
        let Some(username) = cfg.bot.clone() else { return };
        if cfg.status == Status::Deleted {
            if let Some((_, task)) = self.bots.write().await.remove(&cfg.id) {
                task.abort();
                tracing::info!(coworker = %cfg.id, "coworker deleted; stopped listening");
            }
            return;
        }
        if self.bots.read().await.contains_key(&cfg.id) {
            return;
        }
        // The bot's token: the bot-tokens bucket (setup, bootstrap), or BOT_TOKEN_<COWORKER>.
        let env_key = format!("BOT_TOKEN_{}", cfg.id.to_uppercase().replace('-', "_"));
        let token = match config_store::bot_token(&self.js, &cfg.id).await {
            Some(t) => t,
            None => match std::env::var(&env_key).ok().filter(|t| !t.is_empty()) {
                Some(t) => {
                    // Bootstrap's bots (.env): copy into the bucket, where setup finds it for change notes.
                    let _ = config_store::put_bot_token(&self.js, &cfg.id, &t).await;
                    t
                }
                None => {
                    tracing::warn!(coworker = %cfg.id, "no bot token; this coworker is not listening (cargo xtask bootstrap)");
                    return;
                }
            },
        };
        let me = match wait_for_me(&self.http, &self.mm, &token).await {
            Ok(me) => me,
            Err(e) => {
                tracing::warn!(coworker = %cfg.id, error = %e, "the bot's token doesn't work; not listening");
                return;
            }
        };
        if me["username"].as_str() != Some(username.as_str()) {
            tracing::warn!(coworker = %cfg.id, expected = %username, got = ?me["username"], "the bot token belongs to another user");
        }
        let bot = Arc::new(Bot { coworker: cfg.id.clone(), token, user_id: me["id"].as_str().unwrap_or_default().into(), username });
        let task = {
            let (c, bot) = (self.clone(), bot.clone());
            tokio::spawn(async move { c.listen(bot).await })
        };
        self.bots.write().await.insert(cfg.id.clone(), (bot, task));
        tracing::info!(coworker = %cfg.id, status = cfg.status.as_str(), "listening for this coworker");
    }

    /// Follows changes to the coworker configs in NATS KV.
    async fn follow_configs(self: Arc<Self>) {
        loop {
            match self.configs.watch().await {
                Ok(Some(mut w)) => {
                    while let Some(Ok(entry)) = w.next().await {
                        if let Ok(cfg) = serde_json::from_slice::<CoworkerConfig>(&entry.value) {
                            self.clone().apply(cfg).await;
                        }
                    }
                }
                Ok(None) => return,
                Err(e) => tracing::warn!(error = %e, "can't watch the coworker configs; retrying"),
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    async fn mm_get(&self, bot: &Bot, path: &str) -> anyhow::Result<Value> {
        let r = self.http.get(format!("{}{path}", self.mm)).bearer_auth(&bot.token).send().await?;
        if !r.status().is_success() {
            anyhow::bail!("GET {path}: {}", r.status());
        }
        Ok(r.json().await?)
    }

    async fn mm_send(&self, bot: &Bot, method: reqwest::Method, path: &str, body: Option<Value>) -> anyhow::Result<Value> {
        let mut req = self.http.request(method.clone(), format!("{}{path}", self.mm)).bearer_auth(&bot.token);
        if let Some(b) = body {
            req = req.json(&b);
        }
        let r = req.send().await?;
        if !r.status().is_success() {
            anyhow::bail!("{method} {path}: {}", r.status());
        }
        Ok(r.json().await.unwrap_or(Value::Null))
    }

    /// One WebSocket for one bot, reconnecting forever. Catches up after every (re)connect.
    async fn listen(self: Arc<Self>, bot: Arc<Bot>) {
        let bot = bot.as_ref();
        let ws_url = format!("{}/api/v4/websocket", self.mm.replacen("http", "ws", 1));
        loop {
            match tokio_tungstenite::connect_async(&ws_url).await {
                Ok((mut ws, _)) => {
                    let auth = json!({ "seq": 1, "action": "authentication_challenge", "data": { "token": bot.token } });
                    if ws.send(WsMessage::Text(auth.to_string())).await.is_err() {
                        continue;
                    }
                    tracing::info!(coworker = %bot.coworker, "WebSocket connected");
                    // Anything posted while we were away (cursor per bot and channel).
                    if let Err(e) = self.catch_up(bot).await {
                        tracing::warn!(coworker = %bot.coworker, error = %e, "catch-up failed; will retry on the next connect");
                    }
                    while let Some(msg) = ws.next().await {
                        match msg {
                            Ok(WsMessage::Text(t)) => self.on_event(bot, &t).await,
                            Ok(WsMessage::Close(_)) | Err(_) => break,
                            _ => {}
                        }
                    }
                    tracing::warn!(coworker = %bot.coworker, "WebSocket closed; reconnecting");
                }
                Err(e) => tracing::warn!(coworker = %bot.coworker, error = %e, "WebSocket connect failed"),
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    async fn on_event(&self, bot: &Bot, text: &str) {
        let Ok(ev) = serde_json::from_str::<Value>(text) else { return };
        if ev["event"] != "posted" {
            return;
        }
        let d = &ev["data"];
        let Ok(post) = serde_json::from_str::<Value>(d["post"].as_str().unwrap_or("{}")) else { return };
        let mentioned: Vec<String> = d["mentions"].as_str().and_then(|m| serde_json::from_str(m).ok()).unwrap_or_default();
        let channel_name = d["channel_name"].as_str().unwrap_or_default().to_string();
        let channel_type = d["channel_type"].as_str().unwrap_or_default().to_string();
        self.on_post(bot, &post, &channel_name, &channel_type, &mentioned).await;
    }

    async fn on_post(&self, bot: &Bot, post: &Value, channel_name: &str, channel_type: &str, mentioned: &[String]) {
        let root_id = post["root_id"].as_str().unwrap_or_default().to_string();
        // A post in an off-limits channel that would have been a job: dropped, and on the record
        // (ADR 0006 layer 2, ADR 0013). The bot shouldn't even be in such a channel.
        if channel_type != "D" && coworker_core::offlimits::mattermost_channel(channel_name) && (mentioned.iter().any(|m| m == &bot.user_id) || mentions(post["message"].as_str().unwrap_or_default(), &bot.username)) {
            let mut ev = coworker_core::audit::AuditEvent::new("connector", "intake_dropped");
            ev.post_id = post["id"].as_str().map(str::to_string);
            ev.coworker = Some(bot.coworker.clone());
            ev.resource_system = Some("mattermost".into());
            ev.resource_id = Some(channel_name.to_string());
            ev.outcome = Some("refused".into());
            ev.reason = Some(coworker_core::offlimits::refusal("The channel", &format!("#{channel_name}")));
            ev.detail = json!({ "user_id": post["user_id"] });
            coworker_core::audit::publish_logged(ev).await;
            tracing::warn!(coworker = %bot.coworker, channel = channel_name, "post in an off-limits channel dropped");
            return;
        }
        let Some(source) = source_of(post, channel_name, channel_type, &bot.user_id, &bot.username, mentioned) else {
            return;
        };
        let post_id = post["id"].as_str().unwrap_or_default().to_string();
        let channel_id = post["channel_id"].as_str().unwrap_or_default().to_string();
        let create_at = post["create_at"].as_i64().unwrap_or(0);
        // A paused coworker creates no jobs (ADR 0010); it says so in the thread instead.
        match self.configs.current(&bot.coworker).await {
            Ok(Some(cfg)) if cfg.status == Status::Paused => {
                let root = if root_id.is_empty() { post_id.clone() } else { root_id.clone() };
                let note = paused_note(&cfg);
                let _ = self.mm_send(bot, reqwest::Method::POST, "/api/v4/posts", Some(json!({ "channel_id": channel_id, "root_id": root, "message": note }))).await;
                tracing::info!(coworker = %bot.coworker, post = %post_id, "coworker is paused; posted the note instead of a job");
                self.advance_cursor(bot, &channel_id, create_at).await;
                return;
            }
            Ok(Some(cfg)) if cfg.status == Status::Deleted => return,
            _ => {}
        }
        // The question's trace starts here; the job carries it to the worker (and the reply back).
        let span = tracing::info_span!("connector intake", otel.name = %format!("connector intake {source}"), otel.kind = "consumer");
        span.set_attribute("coworker.id", bot.coworker.clone());
        span.set_attribute("coworker.source", source);
        span.set_attribute("coworker.post_id", post_id.clone());
        span.set_attribute("coworker.channel", channel_name.to_string());
        let traceparent = span.in_scope(coworker_core::telemetry::current_traceparent);
        coworker_core::telemetry::record_io(
            &span,
            &json!({ "post_id": post_id, "channel": channel_name, "channel_type": channel_type, "source": source, "message": post["message"], "root_id": root_id }),
            &json!({ "job_id": Job::id(&post_id, &bot.coworker), "subject": format!("runs.{}.{source}", bot.coworker) }),
        );
        self.queue_job(bot, source, channel_name, &post_id, &channel_id, root_id, create_at, traceparent).instrument(span).await;
    }

    #[allow(clippy::too_many_arguments)]
    /// Publishes the job (inside the intake span), adds ⏳ and moves the cursor.
    async fn queue_job(&self, bot: &Bot, source: &str, channel_name: &str, post_id: &str, channel_id: &str, root_id: String, create_at: i64, traceparent: Option<String>) {
        let (post_id, channel_id) = (post_id.to_string(), channel_id.to_string());
        let job = Job {
            job_id: Job::id(&post_id, &bot.coworker),
            post_id: post_id.clone(),
            coworker: bot.coworker.clone(),
            source: source.into(),
            channel_id: channel_id.clone(),
            root_id: if root_id.is_empty() { post_id.clone() } else { root_id },
            created_at_ms: create_at,
            traceparent,
        };
        // Status first (only if new), so a fast worker never sees a job without one.
        if queue::get_status(&self.status, &job.job_id).await.state.is_empty() {
            let st = JobStatus { state: "queued".into(), coworker: job.coworker.clone(), channel_id: job.channel_id.clone(), root_id: job.root_id.clone(), post_id: job.post_id.clone(), queued_ms: queue::now_ms(), updated_ms: queue::now_ms(), ..Default::default() };
            queue::put_status(&self.status, &job.job_id, &st).await;
        }
        let mut headers = async_nats::HeaderMap::new();
        headers.insert("Nats-Msg-Id", job.job_id.as_str());
        let ack = match self.js.publish_with_headers(job.subject(), headers, serde_json::to_vec(&job).unwrap_or_default().into()).await {
            Ok(a) => a.await,
            Err(e) => {
                tracing::error!(job = %job.job_id, error = %e, "couldn't publish the job; it will be picked up by catch-up");
                return;
            }
        };
        match ack {
            Ok(a) if a.duplicate => {
                tracing::Span::current().set_attribute("coworker.duplicate", true);
                tracing::info!(job = %job.job_id, "duplicate post event; job already queued")
            }
            Ok(_) => {
                tracing::info!(job = %job.job_id, source, channel = channel_name, "job queued");
                // ⏳ a moment later, in the background. Added at once, it often reaches the
                // asker's web app before the app has the post's id back from its own send, and
                // the app drops a reaction for a post it doesn't know yet: the asker never saw ⏳.
                let (http, url, token) = (self.http.clone(), format!("{}/api/v4/reactions", self.mm), bot.token.clone());
                let body = json!({ "user_id": bot.user_id, "post_id": post_id, "emoji_name": HOURGLASS });
                tokio::spawn(async move {
                    tokio::time::sleep(HOURGLASS_DELAY).await;
                    if let Err(e) = http.post(url).bearer_auth(token).json(&body).send().await {
                        tracing::warn!(error = %e, "couldn't add the ⏳ reaction");
                    }
                });
            }
            Err(e) => {
                tracing::error!(job = %job.job_id, error = %e, "NATS didn't confirm the job; the cursor stays, catch-up retries");
                return;
            }
        }
        // The cursor moves only after NATS confirmed the job (ADR 0009).
        self.advance_cursor(bot, &channel_id, create_at).await;
    }

    fn cursor_key(bot: &Bot, channel_id: &str) -> String {
        format!("cursor.{}.{}", bot.coworker, channel_id)
    }

    async fn advance_cursor(&self, bot: &Bot, channel_id: &str, create_at: i64) {
        let key = Self::cursor_key(bot, channel_id);
        let current = self.cursors.get(&key).await.ok().flatten().and_then(|b| String::from_utf8_lossy(&b).parse::<i64>().ok()).unwrap_or(0);
        if create_at > current {
            let _ = self.cursors.put(&key, create_at.to_string().into()).await;
        }
    }

    /// Posts since the cursor, in every channel the bot is in (DMs included). A channel seen for
    /// the first time starts at "now": history from before the bot joined isn't answered.
    async fn catch_up(&self, bot: &Bot) -> anyhow::Result<()> {
        let channels = self.mm_get(bot, "/api/v4/users/me/channels").await?;
        let mut queued = 0;
        for ch in channels.as_array().cloned().unwrap_or_default() {
            let cid = ch["id"].as_str().unwrap_or_default().to_string();
            let key = Self::cursor_key(bot, &cid);
            let Some(since) = self.cursors.get(&key).await.ok().flatten().and_then(|b| String::from_utf8_lossy(&b).parse::<i64>().ok()) else {
                let _ = self.cursors.put(&key, queue::now_ms().to_string().into()).await;
                continue;
            };
            let page = self.mm_get(bot, &format!("/api/v4/channels/{cid}/posts?since={since}")).await?;
            let mut posts: Vec<Value> = page["posts"].as_object().map(|m| m.values().cloned().collect()).unwrap_or_default();
            posts.retain(|p| p["create_at"].as_i64().unwrap_or(0) > since && p["delete_at"].as_i64().unwrap_or(0) == 0);
            posts.sort_by_key(|p| p["create_at"].as_i64().unwrap_or(0));
            let (name, kind) = (ch["name"].as_str().unwrap_or_default().to_string(), ch["type"].as_str().unwrap_or_default().to_string());
            for p in posts {
                self.on_post(bot, &p, &name, &kind, &[]).await;
                queued += 1;
            }
        }
        tracing::info!(coworker = %bot.coworker, posts_seen = queued, "catch-up done");
        Ok(())
    }

    /// Posts answers from REPLIES in their threads. A reply waits in the stream while Mattermost
    /// is down; `replied` in job-status stops a redelivered reply from being posted twice.
    async fn post_replies(self: Arc<Self>) {
        let consumer = loop {
            let made = async {
                let stream = self.js.get_stream(queue::REPLIES).await.map_err(|e| anyhow::anyhow!("{e}"))?;
                stream
                    .get_or_create_consumer::<async_nats::jetstream::consumer::pull::Config>(
                        queue::POSTER,
                        async_nats::jetstream::consumer::pull::Config { durable_name: Some(queue::POSTER.into()), ack_wait: Duration::from_secs(30), ..Default::default() },
                    )
                    .await
                    .map_err(|e| anyhow::anyhow!("{e}"))
            };
            match made.await {
                Ok(c) => break c,
                Err(e) => {
                    tracing::warn!(error = %e, "REPLIES consumer not ready; retrying");
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        };
        loop {
            let mut msgs = match consumer.fetch().max_messages(10).expires(Duration::from_secs(5)).messages().await {
                Ok(m) => m,
                Err(_) => {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    continue;
                }
            };
            while let Some(Ok(msg)) = msgs.next().await {
                let Ok(reply) = serde_json::from_slice::<Reply>(&msg.payload) else {
                    let _ = msg.ack_with(async_nats::jetstream::AckKind::Term).await;
                    continue;
                };
                let Some(bot) = self.bot(&reply.coworker).await else {
                    let _ = msg.ack_with(async_nats::jetstream::AckKind::Term).await;
                    continue;
                };
                let mut st = queue::get_status(&self.status, &reply.job_id).await;
                if st.replied {
                    let _ = msg.ack().await;
                    continue;
                }
                // Posting the reply, in the question's trace (the reply carries the worker's span).
                let span = tracing::info_span!("connector post reply", otel.name = "connector post reply", otel.kind = "producer");
                let _ = span.set_parent(coworker_core::telemetry::parent_from(reply.traceparent.as_deref()));
                span.set_attribute("coworker.job_id", reply.job_id.clone());
                span.set_attribute("coworker.reply.kind", reply.kind.clone());
                let bot = bot.as_ref();
                let posted = self
                    .mm_send(bot, reqwest::Method::POST, "/api/v4/posts", Some(json!({ "channel_id": reply.channel_id, "root_id": reply.root_id, "message": reply.message })))
                    .instrument(span.clone())
                    .await;
                span.set_attribute("coworker.posted", posted.is_ok());
                coworker_core::telemetry::record_io(
                    &span,
                    &json!({ "job_id": reply.job_id, "kind": reply.kind, "channel_id": reply.channel_id, "root_id": reply.root_id, "message": reply.message }),
                    &match &posted { Ok(p) => json!({ "posted": true, "post_id": p["id"] }), Err(e) => json!({ "posted": false, "error": e.to_string() }) },
                );
                if let Err(e) = posted {
                    tracing::warn!(job = %reply.job_id, error = %e, "couldn't post the reply; it waits in REPLIES");
                    let _ = msg.ack_with(async_nats::jetstream::AckKind::Nak(Some(Duration::from_secs(10)))).await;
                    continue;
                }
                // Approval cards for the writes this run proposed (phase 5), in the same thread.
                for id in &reply.proposals {
                    self.post_card(bot, &reply, id).await;
                }
                // The answer is up: the progress post goes (after, so the thread is never empty).
                self.end_progress(bot, &reply.job_id).await;
                st.replied = true;
                st.updated_ms = queue::now_ms();
                queue::put_status(&self.status, &reply.job_id, &st).await;
                if !reply.post_id.is_empty() {
                    let _ = self.mm_send(bot, reqwest::Method::DELETE, &format!("/api/v4/users/{}/posts/{}/reactions/{HOURGLASS}", bot.user_id, reply.post_id), None).await;
                    let _ = self.mm_send(bot, reqwest::Method::POST, "/api/v4/reactions", Some(json!({ "user_id": bot.user_id, "post_id": reply.post_id, "emoji_name": DONE }))).await;
                }
                tracing::info!(job = %reply.job_id, kind = %reply.kind, "reply posted");
                let _ = msg.ack().await;
            }
        }
    }

    /// An approval card: the draft, and Approve / Reject buttons that Mattermost sends to the
    /// gateway, which checks that the clicker is the person who asked (ADR 0001).
    async fn post_card(&self, bot: &Bot, reply: &Reply, id: &str) {
        let Ok(store) = self.js.get_key_value(queue::PROPOSALS).await else { return };
        let Some(p) = store.get(id).await.ok().flatten().and_then(|b| serde_json::from_slice::<queue::Proposal>(&b).ok()) else {
            tracing::warn!(proposal = id, "no such proposal; no card");
            return;
        };
        let url = std::env::var("APPROVALS_URL").unwrap_or_else(|_| "http://gateway:8080/approvals".into());
        let action = |label: &str, decision: &str, style: &str| json!({ "id": decision, "name": label, "style": style, "integration": { "url": url, "context": { "proposal": p.id, "decision": decision } } });
        let props = json!({ "attachments": [{ "actions": [action("Approve", "approve", "primary"), action("Reject", "reject", "danger")] }] });
        let body = json!({ "channel_id": reply.channel_id, "root_id": reply.root_id, "message": p.card_text(), "props": props });
        match self.mm_send(bot, reqwest::Method::POST, "/api/v4/posts", Some(body)).await {
            Ok(_) => tracing::info!(proposal = id, "approval card posted"),
            Err(e) => tracing::warn!(proposal = id, error = %e, "couldn't post the approval card"),
        }
    }

    /// One "I'm delayed" note in the thread of a job still queued after 3 minutes.
    async fn watch_delays(self: Arc<Self>) {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let Ok(mut keys) = self.status.keys().await else { continue };
            while let Some(Ok(key)) = keys.next().await {
                let Ok(Some(bytes)) = self.status.get(&key).await else { continue };
                let Ok(mut st) = serde_json::from_slice::<JobStatus>(&bytes) else { continue };
                if st.state != "queued" || st.delayed_noted || queue::now_ms() - st.queued_ms < queue::DELAYED_NOTE_AFTER_MS {
                    continue;
                }
                let Some(bot) = self.bot(&st.coworker).await else { continue };
                let bot = bot.as_ref();
                let note = json!({ "channel_id": st.channel_id, "root_id": st.root_id, "message": "I'm delayed, but I have your question. I'll answer here as soon as I can." });
                if self.mm_send(bot, reqwest::Method::POST, "/api/v4/posts", Some(note)).await.is_ok() {
                    st.delayed_noted = true;
                    let _ = self.status.put(&key, serde_json::to_vec(&st).unwrap_or_default().into()).await;
                    tracing::info!(key, "posted the delayed note");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn post(over: Value) -> Value {
        let mut p = json!({ "id": "p1", "user_id": "lee", "message": "@kraki who owns billing?", "type": "", "props": {}, "root_id": "" });
        if let (Value::Object(a), Value::Object(b)) = (&mut p, over) {
            a.extend(b);
        }
        p
    }

    #[test]
    fn the_filter_keeps_mentions_and_dms() {
        let src = |p: Value, name: &str, kind: &str, ids: &[String]| source_of(&p, name, kind, "bot1", "kraki", ids);
        assert_eq!(src(post(json!({})), "eng-all", "O", &[]), Some("mention"));
        assert_eq!(src(post(json!({ "message": "hi" })), "eng-all", "O", &["bot1".into()]), Some("mention"));
        assert_eq!(src(post(json!({ "message": "who owns billing?" })), "x__y", "D", &[]), Some("dm"));
        // ADR 0012: a mention inside a thread is a job; a thread reply without one is not.
        assert_eq!(src(post(json!({ "message": "@kraki and ledger?", "root_id": "r1" })), "eng-all", "O", &[]), Some("mention"));
        assert_eq!(src(post(json!({ "message": "and ledger?", "root_id": "r1" })), "eng-all", "O", &[]), None);
        assert_eq!(src(post(json!({ "message": "and ledger?", "root_id": "r1" })), "x__y", "D", &[]), Some("dm"));
    }

    #[test]
    fn the_filter_drops_bots_system_posts_and_off_limits_channels() {
        let src = |p: Value, name: &str| source_of(&p, name, "O", "bot1", "kraki", &[]);
        assert_eq!(src(post(json!({ "user_id": "bot1" })), "eng-all"), None);
        assert_eq!(src(post(json!({ "props": { "from_bot": "true" } })), "eng-all"), None);
        assert_eq!(src(post(json!({ "type": "system_join_channel" })), "eng-all"), None);
        assert_eq!(src(post(json!({})), "payroll"), None);
        assert_eq!(src(post(json!({ "message": "@kraki-two hi" })), "eng-all"), None);
        // The bot's own progress posts (P3.2-02) never become jobs, even with a mention in them.
        let progress = post(json!({ "user_id": "bot1", "root_id": "r1", "message": "⏳ Checking @kraki tickets…", "props": { "coworker_progress": "r1:kraki" } }));
        assert_eq!(src(progress, "eng-all"), None);
    }
}
