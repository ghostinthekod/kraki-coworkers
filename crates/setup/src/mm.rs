//! The Mattermost REST calls setup needs, with the platform's admin token (ADR 0003: only the
//! setup service holds it) or, for posts, the coworker bot's own token.

use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone)]
pub struct Mattermost {
    http: reqwest::Client,
    base: String,
    admin: String,
}

/// A Mattermost user as setup needs it.
#[derive(Clone, Debug)]
pub struct User {
    pub id: String,
    pub username: String,
    pub email: String,
    pub system_admin: bool,
}

impl Mattermost {
    pub fn new(base: &str, admin: &str) -> Self {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(20)).build().expect("HTTP client");
        Mattermost { http, base: base.trim_end_matches('/').to_string(), admin: admin.to_string() }
    }

    async fn call(&self, method: reqwest::Method, path: &str, token: &str, body: Option<Value>) -> anyhow::Result<Value> {
        let mut req = self.http.request(method.clone(), format!("{}{path}", self.base)).bearer_auth(token);
        if let Some(b) = body {
            req = req.json(&b);
        }
        let resp = req.send().await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            let msg = serde_json::from_str::<Value>(&text).ok().and_then(|v| v["message"].as_str().map(str::to_string)).unwrap_or(text);
            anyhow::bail!("{method} {path}: {status} {msg}");
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    pub async fn get(&self, path: &str) -> anyhow::Result<Value> {
        self.call(reqwest::Method::GET, path, &self.admin, None).await
    }

    pub async fn post(&self, path: &str, body: Value) -> anyhow::Result<Value> {
        self.call(reqwest::Method::POST, path, &self.admin, Some(body)).await
    }

    pub async fn user(&self, id: &str) -> anyhow::Result<User> {
        Ok(to_user(&self.get(&format!("/api/v4/users/{id}")).await?))
    }

    pub async fn user_by_name(&self, username: &str) -> anyhow::Result<Option<User>> {
        match self.get(&format!("/api/v4/users/username/{}", urlencoding::encode(username.trim_start_matches('@')))).await {
            Ok(u) => Ok(Some(to_user(&u))),
            Err(e) if e.to_string().contains("404") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The channel by name in a team: (id, display name, type).
    pub async fn channel_by_name(&self, team_id: &str, name: &str) -> anyhow::Result<Option<(String, String, String)>> {
        match self.get(&format!("/api/v4/teams/{team_id}/channels/name/{}", urlencoding::encode(name))).await {
            Ok(c) => Ok(Some((s(&c, "id"), s(&c, "display_name"), s(&c, "type")))),
            Err(e) if e.to_string().contains("404") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Live check (ADR 0002): is the user an admin of this channel? Never cached.
    pub async fn is_channel_admin(&self, channel_id: &str, user_id: &str) -> anyhow::Result<bool> {
        match self.get(&format!("/api/v4/channels/{channel_id}/members/{user_id}")).await {
            Ok(m) => Ok(m["scheme_admin"].as_bool() == Some(true) || s(&m, "roles").split_whitespace().any(|r| r == "channel_admin")),
            Err(e) if e.to_string().contains("404") => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub async fn is_channel_member(&self, channel_id: &str, user_id: &str) -> anyhow::Result<bool> {
        match self.get(&format!("/api/v4/channels/{channel_id}/members/{user_id}")).await {
            Ok(_) => Ok(true),
            Err(e) if e.to_string().contains("404") => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Public and private channels the user is a member of in this team: (name, display name).
    pub async fn user_channels(&self, user_id: &str, team_id: &str) -> anyhow::Result<Vec<(String, String)>> {
        let list = self.get(&format!("/api/v4/users/{user_id}/teams/{team_id}/channels")).await?;
        let mut out: Vec<(String, String)> = list
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter(|c| matches!(c["type"].as_str(), Some("O") | Some("P")) && c["delete_at"].as_i64().unwrap_or(0) == 0)
            .map(|c| (s(c, "name"), s(c, "display_name")))
            .collect();
        out.sort();
        Ok(out)
    }

    /// Creates a bot (owned by the platform's admin user) and returns its user id.
    pub async fn create_bot(&self, username: &str, display_name: &str, description: &str) -> anyhow::Result<String> {
        let bot = self.post("/api/v4/bots", json!({ "username": username, "display_name": display_name, "description": description })).await?;
        Ok(s(&bot, "user_id"))
    }

    pub async fn update_bot(&self, user_id: &str, display_name: &str, description: &str) -> anyhow::Result<()> {
        self.call(reqwest::Method::PUT, &format!("/api/v4/bots/{user_id}"), &self.admin, Some(json!({ "display_name": display_name, "description": description }))).await?;
        Ok(())
    }

    pub async fn add_to_team(&self, team_id: &str, user_id: &str) -> anyhow::Result<()> {
        self.post(&format!("/api/v4/teams/{team_id}/members"), json!({ "team_id": team_id, "user_id": user_id })).await?;
        Ok(())
    }

    pub async fn add_to_channel(&self, channel_id: &str, user_id: &str) -> anyhow::Result<()> {
        self.post(&format!("/api/v4/channels/{channel_id}/members"), json!({ "user_id": user_id })).await?;
        Ok(())
    }

    pub async fn create_token(&self, user_id: &str) -> anyhow::Result<String> {
        let t = self.post(&format!("/api/v4/users/{user_id}/tokens"), json!({ "description": "coworker connector" })).await?;
        Ok(s(&t, "token"))
    }

    /// Delete (ADR 0004): revoke every token of the bot, then disable it.
    pub async fn retire_bot(&self, user_id: &str) -> anyhow::Result<()> {
        let tokens = self.get(&format!("/api/v4/users/{user_id}/tokens?per_page=200")).await.unwrap_or(Value::Null);
        for t in tokens.as_array().cloned().unwrap_or_default() {
            let _ = self.post("/api/v4/users/tokens/revoke", json!({ "token_id": s(&t, "id") })).await;
        }
        self.post(&format!("/api/v4/bots/{user_id}/disable"), json!({})).await?;
        Ok(())
    }

    /// Opens an interactive dialog (ADR 0003) for the person who triggered a command or button.
    pub async fn open_dialog(&self, trigger_id: &str, url: &str, dialog: Value) -> anyhow::Result<()> {
        self.post("/api/v4/actions/dialogs/open", json!({ "trigger_id": trigger_id, "url": url, "dialog": dialog })).await?;
        Ok(())
    }

    /// Posts as a coworker's bot (setup card, change notes).
    pub async fn post_as(&self, bot_token: &str, channel_id: &str, message: &str, props: Option<Value>) -> anyhow::Result<Value> {
        let mut body = json!({ "channel_id": channel_id, "message": message });
        if let Some(p) = props {
            body["props"] = p;
        }
        self.call(reqwest::Method::POST, "/api/v4/posts", bot_token, Some(body)).await
    }
}

fn s(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or_default().to_string()
}

fn to_user(u: &Value) -> User {
    User {
        id: s(u, "id"),
        username: s(u, "username"),
        email: s(u, "email").to_lowercase(),
        system_admin: s(u, "roles").split_whitespace().any(|r| r == "system_admin"),
    }
}
