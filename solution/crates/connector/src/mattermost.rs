//! Mattermost's REST API, called with a bot's token.

use reqwest::Method;
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone)]
pub(crate) struct Bot {
    pub coworker: String,
    pub token: String,
    pub user_id: String,
    pub username: String,
}

#[derive(Clone)]
pub(crate) struct Mattermost {
    http: reqwest::Client,
    /// Base URL, e.g. http://mattermost:8065
    base: String,
}

impl Mattermost {
    pub fn new(base: String) -> anyhow::Result<Self> {
        Ok(Mattermost { http: reqwest::Client::builder().timeout(Duration::from_secs(30)).build()?, base })
    }

    pub fn websocket_url(&self) -> String {
        format!("{}/api/v4/websocket", self.base.replacen("http", "ws", 1))
    }

    /// The bot behind `token` (GET /users/me), waiting for Mattermost to come up.
    pub async fn login(&self, coworker: &str, token: String) -> anyhow::Result<Bot> {
        for attempt in 0..30 {
            match self.http.get(format!("{}/api/v4/users/me", self.base)).bearer_auth(&token).send().await {
                Ok(r) if r.status().is_success() => {
                    let me: Value = r.json().await?;
                    let field = |k: &str| me[k].as_str().unwrap_or_default().to_string();
                    return Ok(Bot { coworker: coworker.into(), user_id: field("id"), username: field("username"), token });
                }
                Ok(r) if r.status().as_u16() == 401 => anyhow::bail!("the bot token was refused (401)"),
                _ => {
                    tracing::info!(attempt, "waiting for Mattermost");
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        }
        anyhow::bail!("Mattermost did not answer")
    }

    pub async fn get(&self, bot: &Bot, path: &str) -> anyhow::Result<Value> {
        let r = self.http.get(format!("{}{path}", self.base)).bearer_auth(&bot.token).send().await?;
        if !r.status().is_success() {
            anyhow::bail!("GET {path}: {}", r.status());
        }
        Ok(r.json().await?)
    }

    pub async fn send(&self, bot: &Bot, method: Method, path: &str, body: Option<Value>) -> anyhow::Result<Value> {
        let mut req = self.http.request(method.clone(), format!("{}{path}", self.base)).bearer_auth(&bot.token);
        if let Some(b) = body {
            req = req.json(&b);
        }
        let r = req.send().await?;
        if !r.status().is_success() {
            anyhow::bail!("{method} {path}: {}", r.status());
        }
        Ok(r.json().await.unwrap_or(Value::Null))
    }

    /// A new post in a thread; returns the post.
    pub async fn post(&self, bot: &Bot, channel_id: &str, root_id: &str, message: &str) -> anyhow::Result<Value> {
        self.send(bot, Method::POST, "/api/v4/posts", Some(json!({ "channel_id": channel_id, "root_id": root_id, "message": message }))).await
    }

    pub async fn react(&self, bot: &Bot, post_id: &str, emoji: &str) -> anyhow::Result<()> {
        self.send(bot, Method::POST, "/api/v4/reactions", Some(json!({ "user_id": bot.user_id, "post_id": post_id, "emoji_name": emoji }))).await.map(drop)
    }

    pub async fn unreact(&self, bot: &Bot, post_id: &str, emoji: &str) -> anyhow::Result<()> {
        self.send(bot, Method::DELETE, &format!("/api/v4/users/{}/posts/{post_id}/reactions/{emoji}", bot.user_id), None).await.map(drop)
    }
}
