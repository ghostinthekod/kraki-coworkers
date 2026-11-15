//! Catch-up: posts made while the connector was away. A cursor per bot and channel (in the
//! connector's KV bucket) holds the newest post that became a job.

use crate::Connector;
use anyhow::Context;
use crate::filter::{Incoming, Post};
use crate::mattermost::Bot;
use coworker_core::queue;
use serde_json::Value;
use std::collections::HashMap;

impl Connector {
    /// Posts since the cursor, in every channel the bot is in (DMs included).
    pub(crate) async fn catch_up(&self, bot: &Bot) -> anyhow::Result<()> {
        let channels = self.mm.get(bot, "/api/v4/users/me/channels").await?;
        let mut seen = 0;
        for channel in channels.as_array().into_iter().flatten() {
            seen += self.catch_up_channel(bot, channel).await?;
        }
        tracing::info!(coworker = %bot.coworker, posts_seen = seen, "catch-up done");
        Ok(())
    }

    /// A channel seen for the first time starts at "now": history from before the bot joined
    /// isn't answered.
    async fn catch_up_channel(&self, bot: &Bot, channel: &Value) -> anyhow::Result<usize> {
        let field = |k: &str| channel[k].as_str().unwrap_or_default().to_string();
        let id = field("id");
        let Some(since) = self.cursor(bot, &id).await else {
            self.set_cursor(bot, &id, queue::now_ms()).await;
            return Ok(0);
        };
        let posts = self.posts_since(bot, &id, since).await?;
        let seen = posts.len();
        for post in posts {
            self.on_post(bot, Incoming { post, channel_name: field("name"), channel_type: field("type"), mentioned: vec![] }).await;
        }
        Ok(seen)
    }

    /// The channel's posts after `since`, oldest first, without deleted ones.
    async fn posts_since(&self, bot: &Bot, channel_id: &str, since: i64) -> anyhow::Result<Vec<Post>> {
        let page = self.mm.get(bot, &format!("/api/v4/channels/{channel_id}/posts?since={since}")).await?;
        let posts: Option<HashMap<String, Post>> = serde_json::from_value(page["posts"].clone()).context("posts in an unexpected shape")?;
        let mut posts: Vec<Post> = posts.unwrap_or_default().into_values().filter(|p| p.create_at > since && p.delete_at == 0).collect();
        posts.sort_by_key(|p| p.create_at);
        Ok(posts)
    }

    async fn cursor(&self, bot: &Bot, channel_id: &str) -> Option<i64> {
        let bytes = self.cursors.get(cursor_key(bot, channel_id)).await.ok().flatten()?;
        String::from_utf8_lossy(&bytes).parse().ok()
    }

    pub(crate) async fn advance_cursor(&self, bot: &Bot, channel_id: &str, create_at: i64) {
        if create_at > self.cursor(bot, channel_id).await.unwrap_or(0) {
            self.set_cursor(bot, channel_id, create_at).await;
        }
    }

    /// A cursor that can't be written means catch-up looks at those posts again (the jobs
    /// themselves are deduplicated), so it is logged, not fatal.
    async fn set_cursor(&self, bot: &Bot, channel_id: &str, at: i64) {
        if let Err(e) = self.cursors.put(cursor_key(bot, channel_id), at.to_string().into()).await {
            tracing::warn!(coworker = %bot.coworker, channel = channel_id, error = %e, "couldn't move the catch-up cursor");
        }
    }
}

fn cursor_key(bot: &Bot, channel_id: &str) -> String {
    format!("cursor.{}.{}", bot.coworker, channel_id)
}
