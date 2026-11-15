//! Repository files: a directory listing and one file.

use super::{Gitea, ORG, repo_arg};
use crate::Reply;
use crate::args::{arg_str, opt_str};
use coworker_core::mcp::ToolResult;
use coworker_core::token::RunClaims;
use serde_json::{Value, json};

impl Gitea {
    pub(super) async fn list_files(&self, claims: &RunClaims, args: Value) -> Reply {
        let repo = repo_arg(&args, "repo")?;
        let path = opt_str(&args, "path").unwrap_or_default();
        let login = self.login(claims).await?;
        let listing = self.get(&login, &format!("/api/v1/repos/{ORG}/{repo}/contents/{path}")).await?;
        // Each file is a citable source, so "yes, docs/runbook.md exists" can link to it.
        let mut entries = Vec::new();
        let mut sources = Vec::new();
        for e in listing.as_array().into_iter().flatten() {
            let p = e["path"].as_str().unwrap_or_default().to_string();
            if e["type"] == "file" {
                let s = self.file_source(&repo, &p, None);
                entries.push(json!({ "path": p, "type": "file", "source_id": s.id }));
                sources.push(s);
            } else {
                entries.push(json!({ "path": p, "type": e["type"] }));
            }
        }
        Ok(ToolResult::ok(
            json!({ "repository": format!("{ORG}/{repo}"), "path": path, "entries": entries, "note": "read_repo_file returns a file's content and when it last changed" }),
            sources,
        ))
    }

    pub(super) async fn read_file(&self, claims: &RunClaims, args: Value) -> Reply {
        let repo = repo_arg(&args, "repo")?;
        let path = arg_str(&args, "path")?;
        let login = self.login(claims).await?;
        let text = self.raw(&login, &repo, &path).await?;
        let updated = self.last_change(&login, &repo, &path).await;
        let content: String = text.chars().take(6000).collect();
        Ok(ToolResult::ok(json!({ "repository": format!("{ORG}/{repo}"), "path": path, "content": content }), vec![self.file_source(&repo, &path, updated)]))
    }
}
