//! `read_pr`: one pull request in detail: its description, changed files, reviews and comments.

use super::{Gitea, ORG, repo_arg};
use crate::Reply;
use crate::args::id_arg;
use crate::text::age_days;
use coworker_core::mcp::ToolResult;
use coworker_core::source::{PRIVATE, Source};
use coworker_core::token::RunClaims;
use serde_json::{Value, json};

/// The description is cut here; a longer one ends with a note.
const BODY_CHARS: usize = 3000;
/// Changed files listed one by one; the rest are only counted.
const FILES_SHOWN: usize = 50;
/// The newest comments, each cut to `COMMENT_CHARS`.
const COMMENTS_SHOWN: usize = 10;
const COMMENT_CHARS: usize = 500;

impl Gitea {
    pub(super) async fn read_pr(&self, claims: &RunClaims, args: Value) -> Reply {
        let login = self.login(claims).await?;
        let repo = repo_arg(&args, "repo")?;
        let number = id_arg(&args, "number").ok_or_else(|| ToolResult::invalid("`number` is required: the pull request's number, e.g. 1"))?;
        let base = format!("/api/v1/repos/{ORG}/{repo}");
        let pr = self.get(&login, &format!("{base}/pulls/{number}")).await?;
        // The extras are worth having, not worth failing for: a missing list reads as empty.
        let files = self.get(&login, &format!("{base}/pulls/{number}/files?limit={FILES_SHOWN}")).await.unwrap_or_default();
        let reviews = self.get(&login, &format!("{base}/pulls/{number}/reviews")).await.unwrap_or_default();
        let comments = self.get(&login, &format!("{base}/issues/{number}/comments")).await.unwrap_or_default();
        let repo_name = format!("{ORG}/{repo}");
        Ok(ToolResult::ok(details(&pr, &repo_name, &files, &reviews, &comments), vec![source(&pr, &repo_name)]))
    }
}

/// The pull request as the model sees it.
fn details(pr: &Value, repo: &str, files: &Value, reviews: &Value, comments: &Value) -> Value {
    let created = pr["created_at"].as_str().unwrap_or_default();
    json!({
        "id": format!("gitea:pr:{repo}#{}", pr["number"]),
        "repository": repo,
        "number": pr["number"],
        "title": pr["title"],
        "author": pr["user"]["login"],
        "state": state(pr),
        "branch": format!("{} -> {}", pr["head"]["ref"].as_str().unwrap_or("?"), pr["base"]["ref"].as_str().unwrap_or("?")),
        "opened": created,
        "updated": pr["updated_at"],
        "open_for_days": age_days(created),
        "description": cut(pr["body"].as_str().unwrap_or_default(), BODY_CHARS),
        "changed_files": changed_files(files, pr["changed_files"].as_u64()),
        "additions": pr["additions"],
        "deletions": pr["deletions"],
        "reviews": review_states(reviews),
        "comments": newest_comments(comments),
    })
}

fn state(pr: &Value) -> &str {
    if pr["merged"].as_bool() == Some(true) { "merged" } else { pr["state"].as_str().unwrap_or("open") }
}

/// Each changed file with its line counts, and how many there are in all.
fn changed_files(files: &Value, total: Option<u64>) -> Value {
    let list: Vec<Value> = files
        .as_array()
        .into_iter()
        .flatten()
        .take(FILES_SHOWN)
        .map(|f| json!({ "file": f["filename"], "status": f["status"], "additions": f["additions"], "deletions": f["deletions"] }))
        .collect();
    json!({ "count": total.unwrap_or(list.len() as u64), "files": list })
}

/// Who reviewed and how, in Gitea's order. A review request to a team has no user: the team
/// is the reviewer.
fn review_states(reviews: &Value) -> Vec<Value> {
    reviews
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| {
            let reviewer = r["user"]["login"].as_str().or(r["team"]["name"].as_str()).unwrap_or("?");
            json!({ "reviewer": reviewer, "state": review_state(r["state"].as_str().unwrap_or_default()), "comment": cut(r["body"].as_str().unwrap_or_default(), COMMENT_CHARS), "at": r["submitted_at"] })
        })
        .collect()
}

pub(super) fn review_state(gitea: &str) -> &str {
    match gitea {
        "APPROVED" => "approved",
        "REQUEST_CHANGES" => "changes requested",
        "REQUEST_REVIEW" => "review requested",
        "COMMENT" => "commented",
        "PENDING" => "review in progress",
        other => other,
    }
}

/// The newest comments, oldest of them first.
fn newest_comments(comments: &Value) -> Vec<Value> {
    let all = comments.as_array().cloned().unwrap_or_default();
    all.iter()
        .skip(all.len().saturating_sub(COMMENTS_SHOWN))
        .map(|c| json!({ "author": c["user"]["login"], "at": c["created_at"], "text": cut(c["body"].as_str().unwrap_or_default(), COMMENT_CHARS) }))
        .collect()
}

/// At most `max` characters, on a character boundary, with a note when cut.
fn cut(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((i, _)) => format!("{}… (cut; the rest is in Gitea)", &text[..i]),
        None => text.to_string(),
    }
}

fn source(pr: &Value, repo: &str) -> Source {
    Source {
        id: format!("gitea:pr:{repo}#{}", pr["number"]),
        system: "gitea".into(),
        url: pr["html_url"].as_str().unwrap_or_default().to_string(),
        title: format!("{repo} PR #{}: {}", pr["number"], pr["title"].as_str().unwrap_or_default()),
        updated_at: pr["updated_at"].as_str().map(str::to_string),
        restriction: PRIVATE.into(),
        stale: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pull_request_reads_with_its_description_files_and_reviews() {
        let pr = json!({
            "number": 1, "title": "api-gateway: handle retry idempotency", "user": { "login": "taylor.sato" },
            "state": "open", "merged": false, "body": "Retries were not idempotent.",
            "head": { "ref": "fix-retry" }, "base": { "ref": "main" }, "changed_files": 1,
            "created_at": "2026-09-29T15:09:43Z", "html_url": "http://gitea/foo/api-gateway/pulls/1"
        });
        let files = json!([{ "filename": "src/retry.py", "status": "added", "additions": 6, "deletions": 0 }]);
        let reviews = json!([{ "user": null, "team": { "name": "team-eng-api-gateway" }, "state": "REQUEST_REVIEW", "body": "" }]);
        let d = details(&pr, "foo/api-gateway", &files, &reviews, &json!([]));
        assert_eq!(d["id"], "gitea:pr:foo/api-gateway#1");
        assert_eq!(d["description"], "Retries were not idempotent.");
        assert_eq!(d["branch"], "fix-retry -> main");
        assert_eq!(d["changed_files"]["count"], 1);
        assert_eq!(d["changed_files"]["files"][0]["file"], "src/retry.py");
        assert_eq!(d["reviews"][0]["reviewer"], "team-eng-api-gateway");
        assert_eq!(d["reviews"][0]["state"], "review requested");
        assert_eq!(source(&pr, "foo/api-gateway").id, d["id"].as_str().unwrap());
    }

    #[test]
    fn long_text_is_cut_and_only_the_newest_comments_are_kept() {
        assert_eq!(cut("short", 10), "short");
        assert!(cut(&"é".repeat(20), 10).starts_with(&"é".repeat(10)));
        assert!(cut(&"é".repeat(20), 10).ends_with("the rest is in Gitea)"));
        let comments: Vec<Value> = (0..15).map(|n| json!({ "user": { "login": "a" }, "body": format!("c{n}") })).collect();
        let kept = newest_comments(&Value::Array(comments));
        assert_eq!(kept.len(), COMMENTS_SHOWN);
        assert_eq!(kept[0]["text"], "c5");
        assert_eq!(kept[9]["text"], "c14");
    }
}
