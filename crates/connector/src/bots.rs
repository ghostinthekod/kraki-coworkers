//! Which bots listen: one per coworker that has a bot and isn't deleted, following config changes
//! (phase 4, ADR 0007, 0010), plus the alerts bot (ADR 0013).

use crate::mattermost::Bot;
use crate::{Connector, Listening, settings};
use coworker_core::config::{CoworkerConfig, Status};
use coworker_core::config_store;
use futures::StreamExt;
use std::sync::Arc;
use std::time::Duration;

/// The "coworker" whose replies are the auditor's alerts.
pub(crate) const ALERTS: &str = "_alerts";

impl Connector {
    /// Every coworker with a bot that isn't deleted.
    pub(crate) async fn start_bots(self: Arc<Self>) -> anyhow::Result<()> {
        for cfg in self.configs.list().await? {
            self.clone().apply(cfg).await;
        }
        if self.bots.read().await.is_empty() {
            tracing::warn!("no coworker bots yet; waiting for one to be created (/kraki create or cargo xtask bootstrap)");
        }
        Ok(())
    }

    /// The alerts bot posts the auditor's alerts in the private admin channel. It listens to
    /// nothing, so it gets no WebSocket.
    pub(crate) async fn add_alerts_bot(&self, token: Option<String>) {
        let Some(token) = token else {
            tracing::warn!("ALERTS_BOT_TOKEN unset: alerts are on the auditor's page only");
            return;
        };
        match self.mm.login(ALERTS, token).await {
            Ok(bot) => {
                self.bots.write().await.insert(ALERTS.into(), Listening { bot: Arc::new(bot), task: tokio::spawn(async {}) });
                tracing::info!("the alerts bot is ready");
            }
            Err(e) => tracing::warn!(error = %e, "the alerts bot's token doesn't work; alerts are on the auditor's page only"),
        }
    }

    /// Follows changes to the coworker configs in NATS KV.
    pub(crate) async fn follow_configs(self: Arc<Self>) {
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

    /// Starts or stops a coworker's bot to match its current config.
    async fn apply(self: Arc<Self>, cfg: CoworkerConfig) {
        let Some(username) = cfg.bot.clone() else { return };
        if cfg.status == Status::Deleted {
            self.stop(&cfg.id).await;
            return;
        }
        if self.bots.read().await.contains_key(&cfg.id) {
            return;
        }
        let Some(token) = self.bot_token(&cfg.id).await else {
            tracing::warn!(coworker = %cfg.id, "no bot token; this coworker is not listening (cargo xtask bootstrap)");
            return;
        };
        let mut bot = match self.mm.login(&cfg.id, token).await {
            Ok(bot) => bot,
            Err(e) => {
                tracing::warn!(coworker = %cfg.id, error = %e, "the bot's token doesn't work; not listening");
                return;
            }
        };
        if bot.username != username {
            tracing::warn!(coworker = %cfg.id, expected = %username, got = %bot.username, "the bot token belongs to another user");
            bot.username = username;
        }
        self.start_listening(Arc::new(bot)).await;
        tracing::info!(coworker = %cfg.id, status = cfg.status.as_str(), "listening for this coworker");
    }

    async fn start_listening(self: Arc<Self>, bot: Arc<Bot>) {
        let task = tokio::spawn(self.clone().listen(bot.clone()));
        self.bots.write().await.insert(bot.coworker.clone(), Listening { bot, task });
    }

    async fn stop(&self, coworker: &str) {
        if let Some(Listening { task, .. }) = self.bots.write().await.remove(coworker) {
            task.abort();
            tracing::info!(coworker, "coworker deleted; stopped listening");
        }
    }

    /// The bot's token: the bot-tokens bucket (setup, bootstrap), or `BOT_TOKEN_<COWORKER>`.
    async fn bot_token(&self, coworker: &str) -> Option<String> {
        if let Some(t) = config_store::bot_token(&self.js, coworker).await {
            return Some(t);
        }
        let t = settings::bot_token(coworker)?;
        // Bootstrap's bots (.env): copy into the bucket, where setup finds it for change notes.
        let _ = config_store::put_bot_token(&self.js, coworker, &t).await;
        Some(t)
    }
}
