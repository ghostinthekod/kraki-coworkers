//! The asker's own recent activity.

use super::{Gitea, ORG};
use crate::Reply;
use coworker_core::mcp::ToolResult;
use coworker_core::source::{PRIVATE, Source};
use coworker_core::token::RunClaims;
use serde_json::{Value, json};

impl Gitea {
    /// The asker's Gitea activity feed (pushes, pull requests, new repositories), newest first,
    /// and the repositories they were last active in. Read as the asker, so it holds only what
    /// they can see. Falls back to their pull requests when the feed is empty (e.g. history
    /// imported without activity records).
    pub(super) async fn my_recent_work(&self, claims: &RunClaims) -> Reply {
        let Some(login) = self.login(claims).await? else {
            return Err(ToolResult::rejected("this run has no requester, so there is no \"my\" work to look up"));
        };
        let mut events = self.feed(&login).await;
        let mut basis = "activity feed";
        if events.is_empty() {
            basis = "your pull requests (the activity feed is empty)";
            events = self.pull_requests_opened(&login).await;
        }
        events.sort_by(|a, b| b["when"].as_str().cmp(&a["when"].as_str()));
        let repos = recent_repositories(&events);
        let sources = repos.iter().map(|r| self.repo_source(r)).collect();
        Ok(ToolResult::ok(json!({ "person": login, "based_on": basis, "repositories": repos, "recent": events.iter().take(15).collect::<Vec<_>>() }), sources))
    }

    async fn feed(&self, login: &str) -> Vec<Value> {
        let path = format!("/api/v1/users/{}/activities/feeds?only-performed-by=true&limit=30", urlencoding::encode(login));
        let feed = self.get(&Some(login.to_string()), &path).await.ok();
        feed.as_ref().and_then(Value::as_array).into_iter().flatten().filter_map(feed_event).collect()
    }

    /// Pull requests the person opened, as events.
    async fn pull_requests_opened(&self, login: &str) -> Vec<Value> {
        let path = format!("/api/v1/repos/issues/search?type=pulls&state=all&created=true&owner={ORG}&limit=30");
        let prs = self.get(&Some(login.to_string()), &path).await.ok();
        prs.as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|p| {
                json!({
                    "when": p["updated_at"].as_str().or(p["created_at"].as_str()),
                    "action": "opened a pull request",
                    "repository": p["repository"]["full_name"],
                    "detail": format!("#{} {}", p["number"], p["title"].as_str().unwrap_or_default()),
                })
            })
            .collect()
    }

    fn repo_source(&self, repo: &Value) -> Source {
        let name = repo["repository"].as_str().unwrap_or_default();
        Source {
            id: format!("gitea:repo:{name}"),
            system: "gitea".into(),
            url: format!("{}/{name}", self.public_url),
            title: name.to_string(),
            updated_at: repo["last_active"].as_str().map(str::to_string),
            restriction: PRIVATE.into(),
            stale: false,
        }
    }
}

/// One activity-feed entry in plain terms, or None for kinds people don't care about.
fn feed_event(a: &Value) -> Option<Value> {
    let action = match a["op_type"].as_str()? {
        "commit_repo" => "pushed commits",
        "create_repo" => "created the repository",
        "create_pull_request" => "opened a pull request",
        "merge_pull_request" | "auto_merge_pull_request" => "merged a pull request",
        "close_pull_request" => "closed a pull request",
        "comment_pull" | "approve_pull_request" | "reject_pull_request" => "reviewed a pull request",
        "create_issue" => "opened an issue",
        "comment_issue" => "commented on an issue",
        "push_tag" => "pushed a tag",
        "create_branch" => "created a branch",
        _ => return None,
    };
    let branch = a["ref_name"].as_str().unwrap_or_default().trim_start_matches("refs/heads/").to_string();
    Some(json!({
        "when": a["created"],
        "action": action,
        "repository": a["repo"]["full_name"],
        "detail": if branch.is_empty() { Value::Null } else { json!(format!("branch {branch}")) },
    }))
}

/// Repositories in `events` (newest first), each once, with when the person was last active
/// there and how many of the events were in it.
fn recent_repositories(events: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for e in events {
        let Some(name) = e["repository"].as_str() else { continue };
        match out.iter_mut().find(|r| r["repository"] == name) {
            Some(r) => r["events"] = json!(r["events"].as_u64().unwrap_or(0) + 1),
            None => out.push(json!({ "repository": name, "last_active": e["when"], "events": 1 })),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_feed_becomes_plain_events_and_recent_repositories() {
        let feed = json!([
            { "op_type": "commit_repo", "ref_name": "refs/heads/main", "created": "2026-11-10T09:00:00Z", "repo": { "full_name": "foo/api-gateway" } },
            { "op_type": "star_repo", "created": "2026-11-09T09:00:00Z", "repo": { "full_name": "foo/billing" } },
            { "op_type": "create_pull_request", "created": "2026-11-08T09:00:00Z", "repo": { "full_name": "foo/billing" } },
            { "op_type": "commit_repo", "created": "2026-11-07T09:00:00Z", "repo": { "full_name": "foo/api-gateway" } }
        ]);
        let events: Vec<Value> = feed.as_array().unwrap().iter().filter_map(feed_event).collect();
        assert_eq!(events.len(), 3, "starring isn't work");
        assert_eq!(events[0]["action"], "pushed commits");
        assert_eq!(events[0]["detail"], "branch main");
        let repos = recent_repositories(&events);
        assert_eq!(repos.iter().map(|r| r["repository"].as_str().unwrap()).collect::<Vec<_>>(), vec!["foo/api-gateway", "foo/billing"]);
        assert_eq!(repos[0]["events"], 2);
        assert_eq!(repos[0]["last_active"], "2026-11-10T09:00:00Z");
    }
}
