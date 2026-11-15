//! Mattermost: no impersonation, so the server reads with the platform's admin token and checks
//! first that the requester is a member of the channel (ADR 0001). Off-limits channels are refused
//! for everyone, members included (ADR 0006).
//!
//! Three internal tools serve the gateway's run token service (only for `act = "gateway"`
//! tokens): `whois` (username -> email, for the identity map), `channel_info` (for the audience)
//! and `get_post` (who wrote a post, and where: the production run token path, phase 3).

mod channel;
mod post;

use crate::args::{arg_str, tool};
use crate::http::Http;
use crate::{Reply, System, ToolFuture};
use coworker_core::mcp::{ToolDef, ToolResult};
use coworker_core::token::RunClaims;
use serde_json::{Value, json};

/// Mattermost teams to look channels up in, in order.
const TEAMS: &[&str] = &["foo", "labs"];
pub const GATEWAY_ACTOR: &str = "gateway";
const INTERNAL_TOOLS: [&str; 3] = ["whois", "channel_info", "get_post"];

pub struct Config {
    pub url: String,
    /// Where people open Mattermost (links in sources).
    pub public_url: String,
    pub token: String,
}

pub struct Mattermost {
    http: Http,
    public_url: String,
}

impl Mattermost {
    pub fn new(cfg: Config) -> Self {
        Mattermost { http: Http::new(&cfg.url, vec![("Authorization".into(), format!("Bearer {}", cfg.token))]), public_url: cfg.public_url }
    }

    async fn run(&self, claims: &RunClaims, tool: &str, args: Value) -> Reply {
        if INTERNAL_TOOLS.contains(&tool) && claims.act != GATEWAY_ACTOR {
            return Err(ToolResult::rejected(format!("`{tool}` is for the gateway only")));
        }
        match tool {
            "read_channel" => self.read_channel(claims, args).await,
            "whois" => self.whois(args).await,
            "channel_info" => self.channel_info(args).await,
            "get_post" => self.get_post(args).await,
            _ => Err(ToolResult::invalid(format!("unknown tool `{tool}`"))),
        }
    }

    async fn user(&self, username: &str) -> Option<Value> {
        self.http.get(&format!("/api/v4/users/username/{}", urlencoding::encode(username)), &[]).await.ok()
    }

    /// (username, is a bot) for a user id.
    async fn username(&self, user_id: &str) -> Option<(String, bool)> {
        let u = self.http.get(&format!("/api/v4/users/{user_id}"), &[]).await.ok()?;
        Some((u["username"].as_str()?.to_string(), u["is_bot"].as_bool().unwrap_or(false)))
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

    async fn whois(&self, args: Value) -> Reply {
        let username = arg_str(&args, "username")?;
        let u = self.user(&username).await.ok_or_else(|| ToolResult::rejected(format!("no Mattermost user `{username}`")))?;
        Ok(ToolResult::ok(json!({ "id": u["id"], "username": u["username"], "email": u["email"], "is_bot": u["is_bot"] }), vec![]))
    }

    async fn channel_info(&self, args: Value) -> Reply {
        let name = arg_str(&args, "channel")?;
        let (team, c) = self.channel(&name).await.ok_or_else(|| ToolResult::rejected(format!("no Mattermost channel `{name}`")))?;
        let stats = self.http.get(&format!("/api/v4/channels/{}/stats", c["id"].as_str().unwrap_or_default()), &[]).await.ok();
        Ok(ToolResult::ok(json!({ "id": c["id"], "name": c["name"], "team": team, "type": c["type"], "member_count": stats.and_then(|s| s["member_count"].as_u64()) }), vec![]))
    }
}

/// The post was made by a bot integration (Mattermost marks it in its props).
fn from_bot(post: &Value) -> bool {
    let p = &post["props"]["from_bot"];
    p.as_str() == Some("true") || p.as_bool() == Some(true)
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
            tool("get_post", "Internal (gateway only): a post with its author, channel and thread root.", json!({ "post_id": { "type": "string" } }), &["post_id"]),
        ]
    }

    fn call<'a>(&'a self, claims: &'a RunClaims, tool: &'a str, args: Value) -> ToolFuture<'a> {
        Box::pin(self.run(claims, tool, args))
    }
}
