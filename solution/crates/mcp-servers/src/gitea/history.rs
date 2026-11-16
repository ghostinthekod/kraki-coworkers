//! `repo_history` (P8-05): the newest commits of one repository, or of one file in it.

use super::{Gitea, ORG, repo_arg};
use crate::Reply;
use crate::args::opt_str;
use coworker_core::mcp::ToolResult;
use coworker_core::source::{PRIVATE, Source};
use coworker_core::token::RunClaims;
use serde_json::{Value, json};

/// Commits returned, newest first.
const COMMITS_SHOWN: usize = 20;
/// Files listed per commit; the rest are only counted.
const FILES_PER_COMMIT: usize = 10;

impl Gitea {
    pub(super) async fn repo_history(&self, claims: &RunClaims, args: Value) -> Reply {
        let login = self.login(claims).await?;
        let repo = repo_arg(&args, "repo")?;
        let path = opt_str(&args, "path");
        let query = match &path {
            Some(p) => format!("limit={COMMITS_SHOWN}&path={}", urlencoding::encode(p)),
            None => format!("limit={COMMITS_SHOWN}"),
        };
        let list = self.get(&login, &format!("/api/v1/repos/{ORG}/{repo}/commits?{query}")).await?;
        let repo_name = format!("{ORG}/{repo}");
        let commits: Vec<&Value> = list.as_array().into_iter().flatten().take(COMMITS_SHOWN).collect();
        let items: Vec<Value> = commits.iter().map(|c| commit(c, &repo_name)).collect();
        let sources = commits.iter().map(|c| source(c, &repo_name)).collect();
        let note = if items.is_empty() { Some(format!("no commits found in {repo_name}{}", path.as_deref().map(|p| format!(" touching {p}")).unwrap_or_default())) } else { None };
        Ok(ToolResult::ok(json!({ "repository": repo_name, "path": path, "commits": items, "note": note }), sources))
    }
}

/// One commit as the model sees it: when, who, what, and which files.
fn commit(c: &Value, repo: &str) -> Value {
    let files: Vec<&str> = c["files"].as_array().into_iter().flatten().filter_map(|f| f["filename"].as_str()).collect();
    json!({
        "id": commit_id(c, repo),
        "date": c["commit"]["author"]["date"],
        "author": author(c),
        "message": c["commit"]["message"].as_str().unwrap_or_default().lines().next().unwrap_or_default(),
        "files": files.iter().take(FILES_PER_COMMIT).collect::<Vec<_>>(),
        "files_changed": files.len(),
    })
}

/// `Full Name (login)` when the commit is linked to a Gitea user, else the name in the commit.
fn author(c: &Value) -> String {
    let name = c["commit"]["author"]["name"].as_str().unwrap_or("?");
    match c["author"]["login"].as_str() {
        Some(login) if login != name => format!("{name} ({login})"),
        _ => name.to_string(),
    }
}

fn commit_id(c: &Value, repo: &str) -> String {
    let sha = c["sha"].as_str().unwrap_or_default();
    format!("gitea:commit:{repo}@{}", &sha[..sha.len().min(10)])
}

fn source(c: &Value, repo: &str) -> Source {
    let message = c["commit"]["message"].as_str().unwrap_or_default().lines().next().unwrap_or_default();
    Source {
        id: commit_id(c, repo),
        system: "gitea".into(),
        url: c["html_url"].as_str().unwrap_or_default().to_string(),
        title: format!("{repo} commit: {message}"),
        updated_at: c["commit"]["author"]["date"].as_str().map(str::to_string),
        restriction: PRIVATE.into(),
        stale: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_reads_with_its_author_message_and_files() {
        let c = json!({
            "sha": "0123456789abcdef", "html_url": "http://gitea/foo/api-gateway/commit/0123456789abcdef",
            "author": { "login": "noa.tanaka" },
            "commit": { "message": "Update CODEOWNERS after reorg\n\nteam-atlas was dissolved", "author": { "name": "Noa Tanaka", "date": "2026-07-05T10:00:00Z" } },
            "files": [{ "filename": "CODEOWNERS" }]
        });
        let item = commit(&c, "foo/api-gateway");
        assert_eq!(item["id"], "gitea:commit:foo/api-gateway@0123456789");
        assert_eq!(item["author"], "Noa Tanaka (noa.tanaka)");
        assert_eq!(item["message"], "Update CODEOWNERS after reorg");
        assert_eq!(item["files"], json!(["CODEOWNERS"]));
        let src = source(&c, "foo/api-gateway");
        assert_eq!(src.id, item["id"].as_str().unwrap());
        assert_eq!(src.updated_at.as_deref(), Some("2026-07-05T10:00:00Z"));
    }

    #[test]
    fn an_unlinked_author_keeps_the_commit_name() {
        let c = json!({ "sha": "abc", "author": null, "commit": { "message": "x", "author": { "name": "Lee Kowalski" } } });
        assert_eq!(author(&c), "Lee Kowalski");
        assert_eq!(commit_id(&c, "foo/checkout"), "gitea:commit:foo/checkout@abc");
    }
}
