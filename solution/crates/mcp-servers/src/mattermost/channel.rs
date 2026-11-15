//! `read_channel`: a channel's recent top-level posts, for a requester who is a member.

use super::Mattermost;
use crate::Reply;
use crate::args::arg_str;
use crate::text::utc_from_ms;
use coworker_core::mcp::ToolResult;
use coworker_core::offlimits;
use coworker_core::source::{PRIVATE, PUBLIC, Source};
use coworker_core::token::RunClaims;
use serde_json::{Value, json};
use std::collections::HashMap;

impl Mattermost {
    pub(super) async fn read_channel(&self, claims: &RunClaims, args: Value) -> Reply {
        let name = offlimits::channel_name(&arg_str(&args, "channel")?);
        if offlimits::mattermost_channel(&name) {
            return Err(ToolResult::rejected(offlimits::refusal("The channel", &format!("#{name}"))));
        }
        if !claims.scope.mattermost_channels.contains(&name) {
            return Err(ToolResult::rejected(format!("#{name} is outside this coworker's channels ({})", claims.scope.mattermost_channels.join(", "))));
        }
        let (team, channel) = self.channel(&name).await.ok_or_else(|| ToolResult::rejected(format!("no channel #{name}")))?;
        let cid = channel["id"].as_str().unwrap_or_default();
        // Scheduled runs (no requester) read their scope only.
        if let Some(username) = &claims.sub {
            self.check_member(username, cid, &name).await?;
        }
        let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(30).clamp(1, 100) as usize;
        let items = self.top_level_posts(cid, limit).await?;
        let source = Source {
            id: format!("mattermost:channel:{name}"),
            system: "mattermost".into(),
            url: format!("{}/{team}/channels/{name}", self.public_url),
            title: format!("#{name}"),
            updated_at: None,
            restriction: if channel["type"] == "P" { PRIVATE } else { PUBLIC }.into(),
            stale: false,
        };
        Ok(ToolResult::ok(json!({ "channel": name, "recent_posts": items }), vec![source]))
    }

    /// The requester must be a member of the channel (ADR 0001).
    async fn check_member(&self, username: &str, channel_id: &str, name: &str) -> Result<(), ToolResult> {
        let user = self.user(username).await.ok_or_else(|| ToolResult::rejected(format!("{username} has no Mattermost account")))?;
        let member = self.http.get(&format!("/api/v4/channels/{channel_id}/members/{}", user["id"].as_str().unwrap_or_default()), &[]).await;
        member.map(drop).map_err(|_| ToolResult::rejected(format!("{username} is not a member of #{name}, so I can't read it for them")))
    }

    /// The newest `limit` top-level posts (replies stay in their threads; no system messages),
    /// with their author and reply count.
    async fn top_level_posts(&self, channel_id: &str, limit: usize) -> Result<Vec<Value>, ToolResult> {
        // Replies come in the same list as top-level posts, newest first. Fetch a wider page than
        // asked for, so `limit: 1` still finds the newest top-level post when the very newest
        // post is a reply in a thread.
        let page = (limit * 10).clamp(50, 200);
        let posts = self.http.get(&format!("/api/v4/channels/{channel_id}/posts?per_page={page}"), &[]).await.map_err(|e| ToolResult::rejected(format!("Mattermost error: {}", e.message)))?;
        let top_level = posts["order"].as_array().into_iter().flatten().map(|id| &posts["posts"][id.as_str().unwrap_or_default()]).filter(|p| is_top_level(p));
        let mut names: HashMap<String, String> = HashMap::new();
        let mut items = Vec::new();
        for p in top_level.take(limit) {
            let uid = p["user_id"].as_str().unwrap_or_default().to_string();
            if !names.contains_key(&uid) {
                names.insert(uid.clone(), self.username(&uid).await.unwrap_or_default().0);
            }
            items.push(json!({ "author": names[&uid], "message": p["message"], "posted": utc_from_ms(p["create_at"].as_i64().unwrap_or(0)), "replies": reply_count(p, &posts) }));
        }
        Ok(items)
    }
}

fn is_top_level(p: &Value) -> bool {
    !p["root_id"].as_str().is_some_and(|r| !r.is_empty()) && !p["type"].as_str().is_some_and(|t| !t.is_empty())
}

/// Mattermost's own count when it gives one, else the replies in the fetched page.
fn reply_count(p: &Value, page: &Value) -> u64 {
    let in_page = page["posts"].as_object().map(|m| m.values().filter(|r| r["root_id"] == p["id"]).count()).unwrap_or(0) as u64;
    p["reply_count"].as_u64().unwrap_or(0).max(in_page)
}
