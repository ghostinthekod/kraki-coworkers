//! Gitea: reads as the requester with the admin token and `Sudo: <login>` (ADR 0001), so Gitea's
//! own permissions decide what they see. A requester with no Gitea account gets nothing.

use crate::http::{Http, env};
use crate::{System, age_days, arg_str, opt_str, tool};
use coworker_core::mcp::{ToolDef, ToolResult};
use coworker_core::source::{PRIVATE, Source};
use coworker_core::token::RunClaims;
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::sync::RwLock;

const ORG: &str = "foo";

pub struct Gitea {
    http: Http,
    /// Identity map slice: email -> Gitea login (ADR 0001). Filled on first use, refreshed on a miss.
    logins: RwLock<HashMap<String, String>>,
}

impl Gitea {
    pub fn from_env() -> anyhow::Result<Self> {
        let token = env("GITEA_TOKEN")?;
        let base = std::env::var("GITEA_URL").unwrap_or_else(|_| "http://gitea:3000".into());
        Ok(Gitea { http: Http::new(&base, vec![("Authorization".into(), format!("token {token}"))]), logins: RwLock::new(HashMap::new()) })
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

    /// The requester's Gitea login, or a rejection when they have no Gitea account.
    async fn login(&self, claims: &RunClaims) -> Result<Option<String>, ToolResult> {
        let Some(email) = claims.email.as_deref().map(str::to_lowercase) else {
            // No requester (scheduled run): coworker scope only, as the platform account.
            return Ok(None);
        };
        if let Some(l) = self.logins.read().await.get(&email) {
            return Ok(Some(l.clone()));
        }
        self.load_logins().await;
        match self.logins.read().await.get(&email) {
            Some(l) => Ok(Some(l.clone())),
            None => Err(ToolResult::rejected(format!(
                "{} has no Gitea account, so I can't look at code or pull requests for them",
                claims.sub.as_deref().unwrap_or("the requester")
            ))),
        }
    }

    async fn get(&self, login: &Option<String>, path: &str) -> Result<Value, ToolResult> {
        let sudo: Vec<(&str, &str)> = login.as_deref().map(|l| vec![("Sudo", l)]).unwrap_or_default();
        self.http.get(path, &sudo).await.map_err(|e| match e.status {
            Some(404) => ToolResult::rejected("not found, or not visible to the requester in Gitea"),
            Some(403) => ToolResult::rejected("the requester has no access to this in Gitea"),
            _ => ToolResult::rejected(format!("Gitea error: {}", e.message)),
        })
    }

    async fn raw(&self, login: &Option<String>, repo: &str, path: &str) -> Result<String, ToolResult> {
        let sudo: Vec<(&str, &str)> = login.as_deref().map(|l| vec![("Sudo", l)]).unwrap_or_default();
        self.http.get_text(&format!("/api/v1/repos/{ORG}/{repo}/raw/{path}"), &sudo).await.map_err(|e| match e.status {
            Some(404) => ToolResult::rejected(format!("{ORG}/{repo} has no file `{path}`, or the requester can't see it")),
            _ => ToolResult::rejected(format!("Gitea error: {}", e.message)),
        })
    }

    /// When a file last changed (its latest commit), for freshness.
    async fn last_change(&self, login: &Option<String>, repo: &str, path: &str) -> Option<String> {
        let commits = self.get(login, &format!("/api/v1/repos/{ORG}/{repo}/commits?path={}&limit=1", urlencoding::encode(path))).await.ok()?;
        commits[0]["commit"]["committer"]["date"].as_str().or(commits[0]["created"].as_str()).map(str::to_string)
    }

    fn file_source(repo: &str, path: &str, updated_at: Option<String>) -> Source {
        Source {
            id: format!("gitea:file:{ORG}/{repo}:{path}"),
            system: "gitea".into(),
            url: format!("{}/{ORG}/{repo}/src/branch/main/{path}", public_url()),
            title: format!("{ORG}/{repo}: {path}"),
            updated_at,
            restriction: PRIVATE.into(),
            stale: false,
        }
    }

    async fn who_owns(&self, claims: &RunClaims, args: Value) -> ToolResult {
        let service = match arg_str(&args, "service") {
            Ok(s) => s.trim_start_matches(&format!("{ORG}/")).to_lowercase(),
            Err(e) => return e,
        };
        let login = match self.login(claims).await {
            Ok(l) => l,
            Err(e) => return e,
        };
        let text = match self.raw(&login, &service, "CODEOWNERS").await {
            Ok(t) => t,
            Err(e) => return e,
        };
        let owners: Vec<String> = text
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .flat_map(|l| l.split_whitespace().skip(1))
            .map(|o| o.trim_start_matches('@').trim_start_matches(&format!("{ORG}/")).to_string())
            .collect();
        let notes: Vec<String> =
            text.lines().filter_map(|l| l.trim_start().strip_prefix('#')).map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect();
        let mut teams = Vec::new();
        for o in &owners {
            // Team names aren't sensitive: check existence with the platform's own access, since
            // team search depends on org visibility the requester may not have.
            if let Ok(found) = self.get(&None, &format!("/api/v1/orgs/{ORG}/teams/search?q={}", urlencoding::encode(o))).await {
                let exists = found["data"].as_array().is_some_and(|d| d.iter().any(|t| t["name"].as_str() == Some(o)));
                teams.push(json!({ "team": o, "exists_in_gitea": exists, "mattermost_channel": o }));
            }
        }
        let updated = self.last_change(&login, &service, "CODEOWNERS").await;
        ToolResult::ok(
            json!({
                "service": service,
                "repository": format!("{ORG}/{service}"),
                "owners": owners,
                "codeowners_notes": notes,
                "teams": teams,
                "note": "CODEOWNERS is the source of truth for ownership; the team's Mattermost channel has the same name as the team."
            }),
            vec![Self::file_source(&service, "CODEOWNERS", updated)],
        )
    }

    async fn list_files(&self, claims: &RunClaims, args: Value) -> ToolResult {
        let repo = match arg_str(&args, "repo") {
            Ok(r) => r.trim_start_matches(&format!("{ORG}/")).to_string(),
            Err(e) => return e,
        };
        let path = opt_str(&args, "path").unwrap_or_default();
        let login = match self.login(claims).await {
            Ok(l) => l,
            Err(e) => return e,
        };
        let listing = match self.get(&login, &format!("/api/v1/repos/{ORG}/{repo}/contents/{path}")).await {
            Ok(v) => v,
            Err(e) => return e,
        };
        // Each file is a citable source, so "yes, docs/runbook.md exists" can link to it.
        let mut entries = Vec::new();
        let mut sources = Vec::new();
        for e in listing.as_array().cloned().unwrap_or_default() {
            let p = e["path"].as_str().unwrap_or_default().to_string();
            if e["type"] == "file" {
                let s = Self::file_source(&repo, &p, None);
                entries.push(json!({ "path": p, "type": "file", "source_id": s.id }));
                sources.push(s);
            } else {
                entries.push(json!({ "path": p, "type": e["type"] }));
            }
        }
        ToolResult::ok(
            json!({ "repository": format!("{ORG}/{repo}"), "path": path, "entries": entries, "note": "read_repo_file returns a file's content and when it last changed" }),
            sources,
        )
    }

    /// One call for "is there a runbook for X": the repository's runbook and credentials docs in
    /// full. Small models rarely chain list_repo_files and read_repo_file on their own (P1 evals
    /// C1, C2, C5), and the wiki's Service Catalog is often out of date about where runbooks live.
    async fn find_runbook(&self, claims: &RunClaims, args: Value) -> ToolResult {
        let repo = match arg_str(&args, "service") {
            Ok(r) => r.trim_start_matches(&format!("{ORG}/")).to_string(),
            Err(e) => return e,
        };
        let login = match self.login(claims).await {
            Ok(l) => l,
            Err(e) => return e,
        };
        if self.get(&login, &format!("/api/v1/repos/{ORG}/{repo}")).await.is_err() {
            // Not an error for the model: the runbook may still be in the wiki (eval P5).
            return ToolResult::ok(
                json!({ "repository": null, "files": [], "note": format!("No repository named `{repo}` is visible to the requester. Search the wiki for 'Runbook: {repo}' (search_docs) before answering.") }),
                vec![],
            );
        }
        let docs: Vec<String> = self
            .get(&login, &format!("/api/v1/repos/{ORG}/{repo}/contents/docs"))
            .await
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter(|e| e["type"] == "file")
            .filter_map(|e| e["path"].as_str().map(str::to_string))
            .collect();
        let mut files = Vec::new();
        let mut sources = Vec::new();
        for path in ["docs/runbook.md", "docs/credentials.md"] {
            if !docs.iter().any(|d| d == path) {
                continue;
            }
            if let Ok(text) = self.raw(&login, &repo, path).await {
                let updated = self.last_change(&login, &repo, path).await;
                let src = Self::file_source(&repo, path, updated.clone());
                files.push(json!({ "path": path, "source_id": src.id, "updated_at": updated, "content": text.chars().take(6000).collect::<String>() }));
                sources.push(src);
            }
        }
        let has_runbook = files.iter().any(|f| f["path"] == "docs/runbook.md");
        let note = match (has_runbook, files.is_empty()) {
            (true, _) => format!("docs/runbook.md exists: answer from its content and cite it. Also search the wiki for 'Runbook: {repo}' (search_docs): a wiki page may add to it or contradict it."),
            (false, false) => format!("There is no docs/runbook.md in the repository. Search the wiki next for 'Runbook: {repo}' (search_docs): the runbook may live there. Answer only from what you read; don't invent steps."),
            (false, true) => format!("{ORG}/{repo} has no docs/runbook.md or docs/credentials.md. Search the wiki next for 'Runbook: {repo}' (search_docs) before saying there is no runbook."),
        };
        ToolResult::ok(json!({ "repository": format!("{ORG}/{repo}"), "files": files, "other_docs": docs, "note": note }), sources)
    }

    async fn read_file(&self, claims: &RunClaims, args: Value) -> ToolResult {
        let (repo, path) = match (arg_str(&args, "repo"), arg_str(&args, "path")) {
            (Ok(r), Ok(p)) => (r.trim_start_matches(&format!("{ORG}/")).to_string(), p),
            (Err(e), _) | (_, Err(e)) => return e,
        };
        let login = match self.login(claims).await {
            Ok(l) => l,
            Err(e) => return e,
        };
        let text = match self.raw(&login, &repo, &path).await {
            Ok(t) => t,
            Err(e) => return e,
        };
        let updated = self.last_change(&login, &repo, &path).await;
        let content: String = text.chars().take(6000).collect();
        ToolResult::ok(json!({ "repository": format!("{ORG}/{repo}"), "path": path, "content": content }), vec![Self::file_source(&repo, &path, updated)])
    }

    async fn list_prs(&self, claims: &RunClaims, args: Value) -> ToolResult {
        let login = match self.login(claims).await {
            Ok(l) => l,
            Err(e) => return e,
        };
        let state = match opt_str(&args, "state").as_deref() {
            None | Some("open") => "open",
            Some("closed") => "closed",
            Some("all") => "all",
            Some(other) => return ToolResult::invalid(format!("`state` must be open, closed or all, not `{other}`")),
        };
        let mine = match mine_param(opt_str(&args, "mine").as_deref(), &login) {
            Ok(m) => m,
            Err(e) => return e,
        };
        let repo = opt_str(&args, "repo").map(|r| r.trim_start_matches(&format!("{ORG}/")).to_string());
        let path = match (&repo, mine) {
            (Some(r), None) => format!("/api/v1/repos/{ORG}/{r}/pulls?state={state}&sort=recentupdate&limit=50"),
            // The cross-repository search knows "mine"; one repository is filtered below.
            (_, m) => format!("/api/v1/repos/issues/search?type=pulls&state={state}&owner={ORG}&limit=50{}", m.map(|m| format!("&{m}")).unwrap_or_default()),
        };
        let prs = match self.get(&login, &path).await {
            Ok(v) => v,
            Err(e) => return e,
        };
        let mut items = Vec::new();
        let mut sources = Vec::new();
        for p in prs.as_array().cloned().unwrap_or_default() {
            let repo_name = p["repository"]["full_name"].as_str().or(p["base"]["repo"]["full_name"].as_str()).unwrap_or_default().to_string();
            if let (Some(r), Some(_)) = (&repo, mine) {
                if repo_name != format!("{ORG}/{r}") {
                    continue;
                }
            }
            let repo = repo_name;
            let created = p["created_at"].as_str().unwrap_or_default().to_string();
            let id = format!("gitea:pr:{repo}#{}", p["number"]);
            items.push(json!({
                "id": id,
                "repository": repo,
                "number": p["number"],
                "title": p["title"],
                "author": p["user"]["login"],
                "state": if p["merged"].as_bool() == Some(true) || p["pull_request"]["merged"].as_bool() == Some(true) { "merged" } else { p["state"].as_str().unwrap_or("open") },
                "opened": created,
                "updated": p["updated_at"],
                "open_for_days": age_days(&created),
            }));
            sources.push(Source {
                id,
                system: "gitea".into(),
                url: p["html_url"].as_str().unwrap_or_default().to_string(),
                title: format!("{repo} PR #{}: {}", p["number"], p["title"].as_str().unwrap_or_default()),
                updated_at: p["updated_at"].as_str().map(str::to_string),
                restriction: PRIVATE.into(),
                stale: false,
            });
        }
        ToolResult::ok(json!({ "state": state, "mine": mine, "pull_requests": items, "count": items.len() }), sources)
    }

    /// The asker's own recent activity: their Gitea activity feed (pushes, pull requests, new
    /// repositories), newest first, and the repositories they were last active in. Read as the
    /// asker, so it holds only what they can see. Falls back to their pull requests when the
    /// feed is empty (e.g. history imported without activity records).
    async fn my_recent_work(&self, claims: &RunClaims, _args: Value) -> ToolResult {
        let login = match self.login(claims).await {
            Ok(Some(l)) => l,
            Ok(None) => return ToolResult::rejected("this run has no requester, so there is no \"my\" work to look up"),
            Err(e) => return e,
        };
        let me = Some(login.clone());
        let feed = self
            .get(&me, &format!("/api/v1/users/{}/activities/feeds?only-performed-by=true&limit=30", urlencoding::encode(&login)))
            .await
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let mut events: Vec<Value> = feed.iter().filter_map(feed_event).collect();
        let mut basis = "activity feed";
        if events.is_empty() {
            basis = "your pull requests (the activity feed is empty)";
            let prs = self
                .get(&me, &format!("/api/v1/repos/issues/search?type=pulls&state=all&created=true&owner={ORG}&limit=30"))
                .await
                .ok()
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default();
            events = prs
                .iter()
                .map(|p| {
                    json!({
                        "when": p["updated_at"].as_str().or(p["created_at"].as_str()),
                        "action": "opened a pull request",
                        "repository": p["repository"]["full_name"],
                        "detail": format!("#{} {}", p["number"], p["title"].as_str().unwrap_or_default()),
                    })
                })
                .collect();
        }
        events.sort_by(|a, b| b["when"].as_str().cmp(&a["when"].as_str()));
        let repos = recent_repositories(&events);
        let sources = repos
            .iter()
            .map(|r| {
                let name = r["repository"].as_str().unwrap_or_default();
                Source {
                    id: format!("gitea:repo:{name}"),
                    system: "gitea".into(),
                    url: format!("{}/{name}", public_url()),
                    title: name.to_string(),
                    updated_at: r["last_active"].as_str().map(str::to_string),
                    restriction: PRIVATE.into(),
                    stale: false,
                }
            })
            .collect();
        ToolResult::ok(json!({ "person": login, "based_on": basis, "repositories": repos, "recent": events.iter().take(15).collect::<Vec<_>>() }), sources)
    }
}

/// `created=true` and friends for Gitea's issue search, which reads them for the user in
/// `Sudo`: the asker from the verified run token. The model can't name someone else. Without a
/// requester the call would run as the admin token's user, so "mine" is refused there.
fn mine_param(mine: Option<&str>, login: &Option<String>) -> Result<Option<&'static str>, ToolResult> {
    let param = match mine {
        None => return Ok(None),
        Some("created") => "created=true",
        Some("review_requested") => "review_requested=true",
        Some("assigned") => "assigned=true",
        Some(other) => return Err(ToolResult::invalid(format!("`mine` must be created, review_requested or assigned, not `{other}`"))),
    };
    if login.is_none() {
        return Err(ToolResult::rejected("this run has no requester, so there are no \"my\" pull requests to look up"));
    }
    Ok(Some(param))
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

pub fn public_url() -> String {
    std::env::var("GITEA_PUBLIC_URL").unwrap_or_else(|_| "http://localhost:3000".into()).trim_end_matches('/').to_string()
}

impl System for Gitea {
    fn name(&self) -> &'static str {
        "gitea"
    }

    fn tools(&self) -> Vec<ToolDef> {
        vec![
            tool(
                "who_owns",
                "Find who owns a service: reads the repository's CODEOWNERS (the source of truth) and checks the owning team exists. Returns owners, any notes such as former owners, and the team's Mattermost channel.",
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
                "list_prs",
                "List pull requests, with how many days each has been open. Optionally for one repository, by state, or only the asker's own with `mine` (use it for 'my PRs', 'PRs I need to review', 'my last PR').",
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
                "my_recent_work",
                "The asker's own recent Gitea activity, newest first: pushes, pull requests and the repositories they were last active in. Use it for 'what was I working on', 'my last project', 'my last commit'.",
                json!({}),
                &[],
            ),
        ]
    }

    fn call<'a>(&'a self, claims: &'a RunClaims, tool: &'a str, args: Value) -> std::pin::Pin<Box<dyn std::future::Future<Output = ToolResult> + Send + 'a>> {
        Box::pin(async move {
            match tool {
                "who_owns" => self.who_owns(claims, args).await,
                "find_runbook" => self.find_runbook(claims, args).await,
                "list_repo_files" => self.list_files(claims, args).await,
                "read_repo_file" => self.read_file(claims, args).await,
                "list_prs" => self.list_prs(claims, args).await,
                "my_recent_work" => self.my_recent_work(claims, args).await,
                _ => ToolResult::invalid(format!("unknown tool `{tool}`")),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mine_maps_to_giteas_own_filters() {
        let lee = Some("lee.kowalski".to_string());
        assert_eq!(mine_param(None, &lee).ok().flatten(), None);
        assert_eq!(mine_param(Some("created"), &lee).ok().flatten(), Some("created=true"));
        assert_eq!(mine_param(Some("review_requested"), &lee).ok().flatten(), Some("review_requested=true"));
        assert_eq!(mine_param(Some("assigned"), &lee).ok().flatten(), Some("assigned=true"));
        // No requester: Gitea would answer for the admin token's user.
        assert!(mine_param(Some("created"), &None).is_err());
        assert!(mine_param(Some("chloe.yamamoto"), &lee).is_err());
    }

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
