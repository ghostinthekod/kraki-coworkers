//! Gitea: reads as the requester with the admin token and `Sudo: <login>` (ADR 0001), so Gitea's
//! own permissions decide what they see. A requester with no Gitea account gets nothing.

mod activity;
mod files;
mod history;
mod ownership;
mod prs;
mod read_pr;

use crate::args::{arg_str, tool};
use crate::http::Http;
use crate::{Reply, System, ToolFuture};
use coworker_core::mcp::{ToolDef, ToolResult};
use coworker_core::source::{PRIVATE, Source};
use coworker_core::token::RunClaims;
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::sync::RwLock;

const ORG: &str = "foo";

pub struct Config {
    pub url: String,
    /// Where people open Gitea (links in sources).
    pub public_url: String,
    pub token: String,
}

pub struct Gitea {
    http: Http,
    public_url: String,
    /// Identity map slice: email -> Gitea login (ADR 0001). Filled on first use, refreshed on a miss.
    logins: RwLock<HashMap<String, String>>,
}

impl Gitea {
    pub fn new(cfg: Config) -> Self {
        Gitea { http: Http::new(&cfg.url, vec![("Authorization".into(), format!("token {}", cfg.token))]), public_url: cfg.public_url, logins: RwLock::new(HashMap::new()) }
    }

    async fn run(&self, claims: &RunClaims, tool: &str, args: Value) -> Reply {
        match tool {
            "who_owns" => self.who_owns(claims, args).await,
            "find_runbook" => self.find_runbook(claims, args).await,
            "list_repo_files" => self.list_files(claims, args).await,
            "read_repo_file" => self.read_file(claims, args).await,
            "repo_history" => self.repo_history(claims, args).await,
            "list_prs" => self.list_prs(claims, args).await,
            "read_pr" => self.read_pr(claims, args).await,
            "my_recent_work" => self.my_recent_work(claims).await,
            _ => Err(ToolResult::invalid(format!("unknown tool `{tool}`"))),
        }
    }

    async fn load_logins(&self) {
        let mut map = HashMap::new();
        for page in 1..=100 {
            let Ok(users) = self.http.get(&format!("/api/v1/admin/users?limit=50&page={page}"), &[]).await else { break };
            let Some(list) = users.as_array().filter(|l| !l.is_empty()) else { break };
            for u in list {
                if let (Some(e), Some(l)) = (u["email"].as_str(), u["login"].as_str()) {
                    map.insert(e.to_lowercase(), l.to_string());
                }
            }
        }
        *self.logins.write().await = map;
    }

    /// The requester's Gitea login, or a rejection when they have no Gitea account. None for a
    /// run with no requester (scheduled): coworker scope only, as the platform account.
    async fn login(&self, claims: &RunClaims) -> Result<Option<String>, ToolResult> {
        let Some(email) = claims.email.as_deref().map(str::to_lowercase) else { return Ok(None) };
        if let Some(l) = self.logins.read().await.get(&email) {
            return Ok(Some(l.clone()));
        }
        self.load_logins().await;
        match self.logins.read().await.get(&email) {
            Some(l) => Ok(Some(l.clone())),
            None => Err(ToolResult::rejected(format!("{} has no Gitea account, so I can't look at code or pull requests for them", claims.sub.as_deref().unwrap_or("the requester")))),
        }
    }

    async fn get(&self, login: &Option<String>, path: &str) -> Result<Value, ToolResult> {
        self.http.get(path, &sudo(login)).await.map_err(|e| match e.status {
            Some(404) => ToolResult::rejected("not found, or not visible to the requester in Gitea"),
            Some(403) => ToolResult::rejected("the requester has no access to this in Gitea"),
            _ => ToolResult::rejected(format!("Gitea error: {}", e.message)),
        })
    }

    /// A file's contents.
    async fn raw(&self, login: &Option<String>, repo: &str, path: &str) -> Result<String, ToolResult> {
        self.http.get_text(&format!("/api/v1/repos/{ORG}/{repo}/raw/{path}"), &sudo(login)).await.map_err(|e| match e.status {
            Some(404) => ToolResult::rejected(format!("{ORG}/{repo} has no file `{path}`, or the requester can't see it")),
            _ => ToolResult::rejected(format!("Gitea error: {}", e.message)),
        })
    }

    /// When a file last changed (its latest commit), for freshness.
    async fn last_change(&self, login: &Option<String>, repo: &str, path: &str) -> Option<String> {
        let commits = self.get(login, &format!("/api/v1/repos/{ORG}/{repo}/commits?path={}&limit=1", urlencoding::encode(path))).await.ok()?;
        commits[0]["commit"]["committer"]["date"].as_str().or(commits[0]["created"].as_str()).map(str::to_string)
    }

    fn file_source(&self, repo: &str, path: &str, updated_at: Option<String>) -> Source {
        Source {
            id: format!("gitea:file:{ORG}/{repo}:{path}"),
            system: "gitea".into(),
            url: format!("{}/{ORG}/{repo}/src/branch/main/{path}", self.public_url),
            title: format!("{ORG}/{repo}: {path}"),
            updated_at,
            restriction: PRIVATE.into(),
            stale: false,
        }
    }
}

fn sudo(login: &Option<String>) -> Vec<(&str, &str)> {
    login.as_deref().map(|l| vec![("Sudo", l)]).unwrap_or_default()
}

/// A repository argument without the org prefix: "foo/ledger" and "ledger" are the same.
fn repo_arg(args: &Value, key: &str) -> Result<String, ToolResult> {
    Ok(arg_str(args, key)?.trim_start_matches(&format!("{ORG}/")).to_string())
}

impl System for Gitea {
    fn name(&self) -> &'static str {
        "gitea"
    }

    fn tools(&self) -> Vec<ToolDef> {
        let mut tools = code_tools();
        tools.extend(work_tools());
        tools
    }

    fn call<'a>(&'a self, claims: &'a RunClaims, tool: &'a str, args: Value) -> ToolFuture<'a> {
        Box::pin(self.run(claims, tool, args))
    }
}

/// Ownership, runbooks and repository files.
fn code_tools() -> Vec<ToolDef> {
    vec![
        tool(
            "who_owns",
            "Find who owns a service: reads the repository's CODEOWNERS (the source of truth) and checks the owning team exists. Returns owners, any notes such as former owners, the team's Mattermost channel, its members when Gitea shows them to the asker, and who was recently active in the repository. Use it for 'who owns X' and for 'who can review' or 'who should I ask about X'.",
            json!({ "service": { "type": "string", "description": "Service / repository name, e.g. api-gateway" } }),
            &["service"],
        ),
        tool(
            "find_runbook",
            "Find a service's runbook in its repository: returns docs/runbook.md and docs/credentials.md in full, if they exist, with when they last changed. Use it for any question about a service's runbook, procedures or credential rotation.",
            json!({ "service": { "type": "string", "description": "Service / repository name, e.g. ledger" } }),
            &["service"],
        ),
        tool(
            "list_repo_files",
            "List files in a repository directory, e.g. to check whether docs/runbook.md exists.",
            json!({
                "repo": { "type": "string", "description": "Repository name, e.g. ledger" },
                "path": { "type": "string", "description": "Directory, e.g. docs (empty for the root)" }
            }),
            &["repo"],
        ),
        tool(
            "read_repo_file",
            "Read a file from a repository, e.g. docs/runbook.md, docs/credentials.md or CODEOWNERS. Returns its content and when it last changed.",
            json!({
                "repo": { "type": "string", "description": "Repository name, e.g. webhooks" },
                "path": { "type": "string", "description": "File path, e.g. docs/runbook.md" }
            }),
            &["repo", "path"],
        ),
        tool(
            "repo_history",
            "Recent commits of one repository, or of one file in it, newest first: date, author, message and changed files. Use it for 'what changed in X recently', 'when did ownership change and who changed it' (path CODEOWNERS).",
            json!({
                "repo": { "type": "string", "description": "Repository name, e.g. api-gateway" },
                "path": { "type": "string", "description": "Only commits touching this file, e.g. CODEOWNERS" }
            }),
            &["repo"],
        ),
    ]
}

/// Pull requests and people's own recent work.
fn work_tools() -> Vec<ToolDef> {
    vec![
        tool(
            "list_prs",
            "List pull requests, with how many days each has been open and where its review stands (waiting, approved, changes requested; and who was asked). Use it for 'waiting on review' and 'has anyone approved'. Optionally for one repository, by state, or only the asker's own with `mine` (use it for 'my PRs', 'PRs I need to review', 'my last PR').",
            json!({
                "repo": { "type": "string", "description": "Repository name; leave out for all repositories" },
                "state": { "type": "string", "enum": ["open", "closed", "all"], "description": "Default open" },
                "mine": {
                    "type": "string",
                    "enum": ["created", "review_requested", "assigned"],
                    "description": "Only the asker's own pull requests: opened by them, waiting for their review, or assigned to them. The asker is fixed by the platform; you can't look up another person's this way."
                }
            }),
            &[],
        ),
        tool(
            "read_pr",
            "Read one pull request in detail: its description, changed files, reviews (who approved or asked for changes, and whose review is still requested) and comments. Use it when the person asks what a pull request does, its status or its review, after list_prs found it.",
            json!({
                "repo": { "type": "string", "description": "Repository name, e.g. api-gateway" },
                "number": { "type": "integer", "description": "Pull request number, e.g. 1" }
            }),
            &["repo", "number"],
        ),
        tool(
            "my_recent_work",
            "The asker's own recent Gitea activity, newest first: pushes, pull requests and the repositories they were last active in. Use it for 'what was I working on', 'my last project', 'my last commit'.",
            json!({}),
            &[],
        ),
    ]
}
