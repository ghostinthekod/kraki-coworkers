//! Mattermost: no impersonation, so the server reads with the platform's admin token and checks
//! first that the requester is a member of the channel (ADR 0001). Off-limits channels are refused
//! for everyone, members included (ADR 0006).
//!
//! Two internal tools serve the gateway's run token service (only for `act = "gateway"` tokens):
//! `whois` (username -> email, for the identity map) and `channel_info` (for the audience).

use crate::http::{Http, env};
use crate::{System, arg_str, tool};
use coworker_core::mcp::{ToolDef, ToolResult};
use coworker_core::offlimits;
use coworker_core::source::{PRIVATE, PUBLIC, Source};
use coworker_core::token::RunClaims;
use serde_json::{Value, json};

/// Mattermost teams to look channels up in, in order.
const TEAMS: &[&str] = &["foo", "labs"];
pub const GATEWAY_ACTOR: &str = "gateway";

pub struct Mattermost {
    http: Http,
}

impl Mattermost {
    pub fn from_env() -> anyhow::Result<Self> {
        let token = env("MATTERMOST_TOKEN")?;
        let base = std::env::var("MATTERMOST_URL").unwrap_or_else(|_| "http://mattermost:8065".into());
        Ok(Mattermost { http: Http::new(&base, vec![("Authorization".into(), format!("Bearer {token}"))]) })
    }

    async fn user(&self, username: &str) -> Option<Value> {
        self.http.get(&format!("/api/v4/users/username/{}", urlencoding::encode(username)), &[]).await.ok()
    }

    /// (team name, channel) for a channel name.
    async fn channel(&self, name: &str) -> Option<(String, Value)> {
        for team in TEAMS {
            if let Ok(c) = self.http.get(&format!("/api/v4/teams/name/{team}/channels/name/{}", urlencoding::encode(name)), &[]).await {
                return Some((team.to_string(), c));
            }
        }
        None
    }

    async fn whois(&self, args: Value) -> ToolResult {
        let username = match arg_str(&args, "username") {
            Ok(u) => u,
            Err(e) => return e,
        };
        match self.user(&username).await {
            Some(u) => ToolResult::ok(json!({ "id": u["id"], "username": u["username"], "email": u["email"], "is_bot": u["is_bot"] }), vec![]),
            None => ToolResult::rejected(format!("no Mattermost user `{username}`")),
        }
    }

    async fn channel_info(&self, args: Value) -> ToolResult {
        let name = match arg_str(&args, "channel") {
            Ok(c) => c,
            Err(e) => return e,
        };
        match self.channel(&name).await {
            Some((team, c)) => {
                let stats = self.http.get(&format!("/api/v4/channels/{}/stats", c["id"].as_str().unwrap_or_default()), &[]).await.ok();
                ToolResult::ok(
                    json!({ "id": c["id"], "name": c["name"], "team": team, "type": c["type"], "member_count": stats.and_then(|s| s["member_count"].as_u64()) }),
                    vec![],
                )
            }
            None => ToolResult::rejected(format!("no Mattermost channel `{name}`")),
        }
    }

    async fn read_channel(&self, claims: &RunClaims, args: Value) -> ToolResult {
        let name = match arg_str(&args, "channel") {
            Ok(c) => c.trim_start_matches('#').to_string(),
            Err(e) => return e,
        };
        if offlimits::mattermost_channel(&name) {
            return ToolResult::rejected(offlimits::refusal("The channel", &format!("#{name}")));
        }
        if !claims.scope.mattermost_channels.contains(&name) {
            return ToolResult::rejected(format!("#{name} is outside this coworker's channels ({})", claims.scope.mattermost_channels.join(", ")));
        }
        let Some((team, channel)) = self.channel(&name).await else {
            return ToolResult::rejected(format!("no channel #{name}"));
        };
        let cid = channel["id"].as_str().unwrap_or_default();
        // Requester must be a member (ADR 0001). Scheduled runs (no requester) read their scope only.
        if let Some(username) = &claims.sub {
            let Some(user) = self.user(username).await else {
                return ToolResult::rejected(format!("{username} has no Mattermost account"));
            };
            let member = self.http.get(&format!("/api/v4/channels/{cid}/members/{}", user["id"].as_str().unwrap_or_default()), &[]).await;
            if member.is_err() {
                return ToolResult::rejected(format!("{username} is not a member of #{name}, so I can't read it for them"));
            }
        }
        let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(30).min(100);
        let posts = match self.http.get(&format!("/api/v4/channels/{cid}/posts?per_page={limit}"), &[]).await {
            Ok(v) => v,
            Err(e) => return ToolResult::rejected(format!("Mattermost error: {}", e.message)),
        };
        let mut items = Vec::new();
        for id in posts["order"].as_array().cloned().unwrap_or_default() {
            let p = &posts["posts"][id.as_str().unwrap_or_default()];
            if p["root_id"].as_str().is_some_and(|r| !r.is_empty()) {
                continue; // root posts only; threads come with read_thread later
            }
            items.push(json!({ "message": p["message"], "at_ms": p["create_at"], "user_id": p["user_id"] }));
        }
        let source = Source {
            id: format!("mattermost:channel:{name}"),
            system: "mattermost".into(),
            url: format!("{}/{team}/channels/{name}", public_url()),
            title: format!("#{name}"),
            updated_at: None,
            restriction: if channel["type"] == "P" { PRIVATE } else { PUBLIC }.into(),
            stale: false,
        };
        ToolResult::ok(json!({ "channel": name, "recent_posts": items }), vec![source])
    }
}

pub fn public_url() -> String {
    std::env::var("MATTERMOST_PUBLIC_URL").unwrap_or_else(|_| "http://localhost:8065".into()).trim_end_matches('/').to_string()
}

impl System for Mattermost {
    fn name(&self) -> &'static str {
        "mattermost"
    }

    fn tools(&self) -> Vec<ToolDef> {
        vec![
            tool(
                "read_channel",
                "Read the recent messages of a Mattermost channel this coworker covers. The person asking must be a member.",
                json!({
                    "channel": { "type": "string", "description": "Channel name, e.g. eng-all" },
                    "limit": { "type": "integer", "description": "How many recent posts (default 30)" }
                }),
                &["channel"],
            ),
            tool("whois", "Internal (gateway only): Mattermost user by username.", json!({ "username": { "type": "string" } }), &["username"]),
            tool("channel_info", "Internal (gateway only): channel type and member count.", json!({ "channel": { "type": "string" } }), &["channel"]),
        ]
    }

    fn call<'a>(&'a self, claims: &'a RunClaims, tool: &'a str, args: Value) -> std::pin::Pin<Box<dyn std::future::Future<Output = ToolResult> + Send + 'a>> {
        Box::pin(async move {
            let internal = matches!(tool, "whois" | "channel_info");
            if internal && claims.act != GATEWAY_ACTOR {
                return ToolResult::rejected(format!("`{tool}` is for the gateway only"));
            }
            match tool {
                "read_channel" => self.read_channel(claims, args).await,
                "whois" => self.whois(args).await,
                "channel_info" => self.channel_info(args).await,
                _ => ToolResult::invalid(format!("unknown tool `{tool}`")),
            }
        })
    }
}
