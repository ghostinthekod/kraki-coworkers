//! `get_post` (internal, gateway only, phase 3): a post as Mattermost records it, so the run
//! token service learns who asked and where from Mattermost itself, never from the worker
//! (ADR 0001).

use super::{Mattermost, from_bot};
use crate::Reply;
use crate::args::arg_str;
use coworker_core::mcp::ToolResult;
use serde_json::{Value, json};
use std::collections::HashMap;

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

impl Mattermost {
    pub(super) async fn get_post(&self, args: Value) -> Reply {
        let id = arg_str(&args, "post_id")?;
        let post = self.http.get(&format!("/api/v4/posts/{}", urlencoding::encode(&id)), &[]).await.map_err(|e| match e.status {
            Some(403 | 404) => ToolResult::rejected(format!("no post `{id}`")),
            _ => ToolResult::rejected(format!("Mattermost error: {}", e.message)),
        })?;
        let (author, author_is_bot) = self.username(&s(&post["user_id"])).await.unwrap_or_default();
        let channel = self.http.get(&format!("/api/v4/channels/{}", s(&post["channel_id"])), &[]).await.unwrap_or_default();
        let root_id = s(&post["root_id"]);
        let thread = if root_id.is_empty() { Vec::new() } else { self.thread_before(&post, &root_id).await };
        let root = thread.iter().find(|p| p["root"] == true);
        Ok(ToolResult::ok(
            json!({
                "post_id": id,
                "message": post["message"],
                "create_at": post["create_at"],
                "type": post["type"],
                "from_bot": from_bot(&post),
                "author": author,
                "author_is_bot": author_is_bot,
                "channel_id": post["channel_id"],
                "channel_name": channel["name"],
                "channel_type": channel["type"].as_str().unwrap_or_default(),
                "dm_usernames": self.dm_usernames(&channel).await,
                "root_id": root_id,
                "root_author": root.map(|r| s(&r["author"])).unwrap_or_default(),
                "root_message": root.map(|r| s(&r["message"])).unwrap_or_default(),
                "thread": thread,
            }),
            vec![],
        ))
    }

    /// The two people in a direct message channel, named "<user id>__<user id>"; none for other
    /// channels.
    async fn dm_usernames(&self, channel: &Value) -> Vec<String> {
        if channel["type"] != "D" {
            return Vec::new();
        }
        let mut names = Vec::new();
        for uid in s(&channel["name"]).split("__") {
            if let Some((u, _)) = self.username(uid).await {
                names.push(u);
            }
        }
        names
    }

    /// The thread so far (ADR 0011): the root and the replies before this post, oldest first.
    /// System messages are left out here; the token service decides about bots and budget.
    async fn thread_before(&self, post: &Value, root_id: &str) -> Vec<Value> {
        let Ok(t) = self.http.get(&format!("/api/v4/posts/{root_id}/thread"), &[]).await else { return Vec::new() };
        let created = post["create_at"].as_i64().unwrap_or(i64::MAX);
        let mut posts: Vec<Value> = t["posts"].as_object().map(|m| m.values().cloned().collect()).unwrap_or_default();
        // Progress posts (P3.2-02) are not part of the conversation.
        posts.retain(|p| p["create_at"].as_i64().unwrap_or(0) < created && s(&p["type"]).is_empty() && p["delete_at"].as_i64().unwrap_or(0) == 0 && !coworker_core::progress::is_progress_post(p));
        posts.sort_by_key(|p| p["create_at"].as_i64().unwrap_or(0));
        let mut names: HashMap<String, (String, bool)> = HashMap::new();
        let mut thread = Vec::new();
        for p in posts {
            let uid = s(&p["user_id"]);
            if !names.contains_key(&uid) {
                names.insert(uid.clone(), self.username(&uid).await.unwrap_or_default());
            }
            let (author, is_bot) = &names[&uid];
            thread.push(json!({ "author": author, "is_bot": *is_bot || from_bot(&p), "create_at": p["create_at"], "message": p["message"], "root": s(&p["id"]) == root_id }));
        }
        thread
    }
}
