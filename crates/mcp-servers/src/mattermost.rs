//! Mattermost: no impersonation, so the server reads with the platform's admin token and checks
//! first that the requester is a member of the channel (ADR 0001). Off-limits channels are refused
//! for everyone, members included (ADR 0006).
//!
//! Two internal tools serve the gateway's run token service (only for `act = "gateway"` tokens):
//! `whois` (username -> email, for the identity map), `channel_info` (for the audience) and
//! `get_post` (who wrote a post, and where: the production run token path, phase 3).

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

    async fn username(&self, user_id: &str) -> Option<(String, bool)> {
        let u = self.http.get(&format!("/api/v4/users/{user_id}"), &[]).await.ok()?;
        Some((u["username"].as_str()?.to_string(), u["is_bot"].as_bool().unwrap_or(false)))
    }

    /// Internal (gateway only, phase 3): a post as Mattermost records it, so the run token
    /// service learns who asked and where from Mattermost itself, never from the worker (ADR 0001).
    async fn get_post(&self, args: Value) -> ToolResult {
        let id = match arg_str(&args, "post_id") {
            Ok(i) => i,
            Err(e) => return e,
        };
        let post = match self.http.get(&format!("/api/v4/posts/{}", urlencoding::encode(&id)), &[]).await {
            Ok(p) => p,
            Err(e) if matches!(e.status, Some(403 | 404)) => return ToolResult::rejected(format!("no post `{id}`")),
            Err(e) => return ToolResult::rejected(format!("Mattermost error: {}", e.message)),
        };
        let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let (author, author_is_bot) = self.username(&s(&post["user_id"])).await.unwrap_or_default();
        let channel = self.http.get(&format!("/api/v4/channels/{}", s(&post["channel_id"])), &[]).await.unwrap_or_default();
        let channel_type = s(&channel["type"]);
        // A direct message channel is named "<user id>__<user id>".
        let mut dm_usernames = Vec::new();
        if channel_type == "D" {
            for uid in s(&channel["name"]).split("__") {
                if let Some((u, _)) = self.username(uid).await {
                    dm_usernames.push(u);
                }
            }
        }
        let root_id = s(&post["root_id"]);
        let (mut root_author, mut root_message) = (String::new(), String::new());
        // The thread so far (ADR 0011): the root and the replies before this post, oldest first.
        // System messages are left out here; the token service decides about bots and budget.
        let mut thread = Vec::new();
        if !root_id.is_empty() {
            if let Ok(t) = self.http.get(&format!("/api/v4/posts/{root_id}/thread"), &[]).await {
                let created = post["create_at"].as_i64().unwrap_or(i64::MAX);
                let mut posts: Vec<Value> = t["posts"].as_object().map(|m| m.values().cloned().collect()).unwrap_or_default();
                // Progress posts (P3.2-02) are not part of the conversation.
                posts.retain(|p| p["create_at"].as_i64().unwrap_or(0) < created && s(&p["type"]).is_empty() && p["delete_at"].as_i64().unwrap_or(0) == 0 && !coworker_core::progress::is_progress_post(p));
                posts.sort_by_key(|p| p["create_at"].as_i64().unwrap_or(0));
                let mut names: std::collections::HashMap<String, (String, bool)> = std::collections::HashMap::new();
                for p in posts {
                    let uid = s(&p["user_id"]);
                    if !names.contains_key(&uid) {
                        let u = self.username(&uid).await.unwrap_or_default();
                        names.insert(uid.clone(), u);
                    }
                    let (author, is_bot) = names[&uid].clone();
                    let from_bot = p["props"]["from_bot"].as_str() == Some("true") || p["props"]["from_bot"].as_bool() == Some(true);
                    if s(&p["id"]) == root_id {
                        root_author = author.clone();
                        root_message = s(&p["message"]);
                    }
                    thread.push(json!({ "author": author, "is_bot": is_bot || from_bot, "create_at": p["create_at"], "message": p["message"], "root": s(&p["id"]) == root_id }));
                }
            }
        }
        ToolResult::ok(
            json!({
                "post_id": id,
                "message": post["message"],
                "create_at": post["create_at"],
                "type": post["type"],
                "from_bot": post["props"]["from_bot"].as_str() == Some("true") || post["props"]["from_bot"].as_bool() == Some(true),
                "author": author,
                "author_is_bot": author_is_bot,
                "channel_id": post["channel_id"],
                "channel_name": channel["name"],
                "channel_type": channel_type,
                "dm_usernames": dm_usernames,
                "root_id": root_id,
                "root_author": root_author,
                "root_message": root_message,
                "thread": thread,
            }),
            vec![],
        )
    }

    async fn read_channel(&self, claims: &RunClaims, args: Value) -> ToolResult {
        let name = match arg_str(&args, "channel") {
            Ok(c) => offlimits::channel_name(&c),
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
        let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(30).clamp(1, 100) as usize;
        // Replies come in the same list as top-level posts, newest first. Fetch a wider page than
        // asked for, so `limit: 1` still finds the newest top-level post when the very newest
        // post is a reply in a thread.
        let page = (limit * 10).clamp(50, 200);
        let posts = match self.http.get(&format!("/api/v4/channels/{cid}/posts?per_page={page}"), &[]).await {
            Ok(v) => v,
            Err(e) => return ToolResult::rejected(format!("Mattermost error: {}", e.message)),
        };
        let mut items = Vec::new();
        let mut names: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        for id in posts["order"].as_array().cloned().unwrap_or_default() {
            if items.len() >= limit {
                break;
            }
            let p = &posts["posts"][id.as_str().unwrap_or_default()];
            if p["root_id"].as_str().is_some_and(|r| !r.is_empty()) || p["type"].as_str().is_some_and(|t| !t.is_empty()) {
                continue; // top-level posts only (replies stay in their threads); no system messages
            }
            let uid = p["user_id"].as_str().unwrap_or_default().to_string();
            if !names.contains_key(&uid) {
                let (name, _) = self.username(&uid).await.unwrap_or_default();
                names.insert(uid.clone(), name);
            }
            // Replies: Mattermost's own count when it gives one, else those in the fetched page.
            let in_page = posts["posts"].as_object().map(|m| m.values().filter(|r| r["root_id"] == p["id"]).count()).unwrap_or(0) as u64;
            let replies = p["reply_count"].as_u64().unwrap_or(0).max(in_page);
            items.push(json!({ "author": names[&uid], "message": p["message"], "posted": crate::utc_from_ms(p["create_at"].as_i64().unwrap_or(0)), "replies": replies }));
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
            tool("get_post", "Internal (gateway only): a post with its author, channel and thread root.", json!({ "post_id": { "type": "string" } }), &["post_id"]),
        ]
    }

    fn call<'a>(&'a self, claims: &'a RunClaims, tool: &'a str, args: Value) -> std::pin::Pin<Box<dyn std::future::Future<Output = ToolResult> + Send + 'a>> {
        Box::pin(async move {
            let internal = matches!(tool, "whois" | "channel_info" | "get_post");
            if internal && claims.act != GATEWAY_ACTOR {
                return ToolResult::rejected(format!("`{tool}` is for the gateway only"));
            }
            match tool {
                "read_channel" => self.read_channel(claims, args).await,
                "whois" => self.whois(args).await,
                "channel_info" => self.channel_info(args).await,
                "get_post" => self.get_post(args).await,
                _ => ToolResult::invalid(format!("unknown tool `{tool}`")),
            }
        })
    }
}
