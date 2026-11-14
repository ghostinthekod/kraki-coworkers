//! Redmine: reads as the requester with the admin key and `X-Redmine-Switch-User: <login>`
//! (ADR 0001), so Redmine's own project memberships decide what they see. Off-limits projects
//! (Security, People Ops) are refused here as well as in the gateway (ADR 0006).
//!
//! Writes (phase 5, ADR 0001): `propose_ticket` only checks a draft, as the requester, and
//! writes nothing; the gateway keeps it as a proposal. `create_ticket`, for the gateway only and
//! only after the requester approved, files it as the **coworker's own Redmine user** (a Reporter
//! in its projects), with who asked for it in the ticket.

use crate::http::{Http, env};
use crate::{System, age_days, opt_str, tool};
use coworker_core::mcp::{ToolDef, ToolResult};
use coworker_core::offlimits;
use coworker_core::source::{PRIVATE, PUBLIC, Source};
use coworker_core::token::RunClaims;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use tokio::sync::RwLock;

pub struct Redmine {
    http: Http,
    /// Identity map slice: email -> Redmine login.
    logins: RwLock<HashMap<String, Option<String>>>,
    /// project id -> (identifier, name, is_public)
    projects: RwLock<HashMap<u64, (String, String, bool)>>,
}

impl Redmine {
    pub fn from_env() -> anyhow::Result<Self> {
        let key = env("REDMINE_API_KEY")?;
        let base = std::env::var("REDMINE_URL").unwrap_or_else(|_| "http://redmine:3000".into());
        Ok(Redmine {
            http: Http::new(&base, vec![("X-Redmine-API-Key".into(), key)]),
            logins: RwLock::new(HashMap::new()),
            projects: RwLock::new(HashMap::new()),
        })
    }

    async fn login(&self, claims: &RunClaims) -> Result<Option<String>, ToolResult> {
        let Some(email) = claims.email.as_deref().map(str::to_lowercase) else { return Ok(None) };
        if let Some(l) = self.logins.read().await.get(&email) {
            return l.clone().map(Some).ok_or_else(|| no_account(claims));
        }
        let found = self.http.get(&format!("/users.json?name={}&limit=5", urlencoding::encode(&email)), &[]).await;
        let login = found.ok().and_then(|v| {
            v["users"].as_array()?.iter().find(|u| u["mail"].as_str().is_some_and(|m| m.eq_ignore_ascii_case(&email)))?["login"].as_str().map(str::to_string)
        });
        self.logins.write().await.insert(email, login.clone());
        login.map(Some).ok_or_else(|| no_account(claims))
    }

    async fn project(&self, id: u64) -> Option<(String, String, bool)> {
        if let Some(p) = self.projects.read().await.get(&id) {
            return Some(p.clone());
        }
        let list = self.http.get("/projects.json?limit=100", &[]).await.ok()?;
        let mut map = self.projects.write().await;
        for p in list["projects"].as_array().cloned().unwrap_or_default() {
            if let (Some(i), Some(ident), Some(n)) = (p["id"].as_u64(), p["identifier"].as_str(), p["name"].as_str()) {
                map.insert(i, (ident.to_string(), n.to_string(), p["is_public"].as_bool().unwrap_or(false)));
            }
        }
        map.get(&id).cloned()
    }

    async fn get(&self, login: &Option<String>, path: &str) -> Result<Value, ToolResult> {
        let switch: Vec<(&str, &str)> = login.as_deref().map(|l| vec![("X-Redmine-Switch-User", l)]).unwrap_or_default();
        self.http.get(path, &switch).await.map_err(|e| match e.status {
            Some(404) => ToolResult::rejected("not found, or not visible to the requester in Redmine"),
            Some(403) => ToolResult::rejected("the requester has no access to this in Redmine"),
            _ => ToolResult::rejected(format!("Redmine error: {}", e.message)),
        })
    }

    /// All issues matching `filter` in the given projects, as the requester (up to 500 per project).
    async fn fetch(&self, login: &Option<String>, projects: &[String], filter: &str) -> Result<Vec<Value>, ToolResult> {
        let mut issues = Vec::new();
        for p in projects {
            for offset in (0..500).step_by(100) {
                let page = self.get(login, &format!("/projects/{p}/issues.json?{filter}&limit=100&offset={offset}")).await?;
                let total = page["total_count"].as_u64().unwrap_or(0);
                issues.extend(page["issues"].as_array().cloned().unwrap_or_default());
                if (offset + 100) as u64 >= total {
                    break;
                }
            }
        }
        Ok(issues)
    }

    fn issue_source(i: &Value, public: bool) -> Source {
        Source {
            id: format!("redmine:issue:{}", i["id"]),
            system: "redmine".into(),
            url: format!("{}/issues/{}", public_url(), i["id"]),
            title: format!("#{} {}", i["id"], i["subject"].as_str().unwrap_or_default()),
            updated_at: i["updated_on"].as_str().map(|s| s[..10.min(s.len())].to_string()),
            restriction: if public { PUBLIC } else { PRIVATE }.into(),
            stale: false,
        }
    }

    async fn query(&self, claims: &RunClaims, args: Value) -> ToolResult {
        let login = match self.login(claims).await {
            Ok(l) => l,
            Err(e) => return e,
        };
        // Which projects: the one asked for (must be in scope and not off limits), else all in scope.
        let projects: Vec<String> = match opt_str(&args, "project") {
            Some(p) if offlimits::redmine_project(&p) => return ToolResult::rejected(offlimits::refusal("The Redmine project", &p)),
            Some(p) if !claims.scope.redmine_projects.contains(&p) => {
                return ToolResult::rejected(format!("project `{p}` is outside this coworker's scope ({})", claims.scope.redmine_projects.join(", ")));
            }
            Some(p) => vec![p],
            None => claims.scope.redmine_projects.clone(),
        };
        let status = match opt_str(&args, "status").as_deref() {
            Some("closed") => "closed",
            Some("all") => "*",
            _ => "open",
        };
        let mut filter = format!("status_id={status}&sort=updated_on:desc");
        match mine_filter(opt_str(&args, "mine").as_deref(), &login) {
            Ok(Some(f)) => filter.push_str(f),
            Ok(None) => {}
            Err(e) => return e,
        }
        if let Some(text) = opt_str(&args, "subject_contains") {
            filter.push_str(&format!("&subject=~{}", urlencoding::encode(&text)));
        }
        if let Some(days) = args.get("created_within_days").and_then(Value::as_u64) {
            filter.push_str(&format!("&created_on=%3E%3Ct-{days}"));
        }
        let group_by = opt_str(&args, "group_by");
        let mut issues = match self.fetch(&login, &projects, &filter).await {
            Ok(i) => i,
            Err(e) => return e,
        };
        // An empty date window is usually a too-narrow question ("this week" against old data),
        // not "no tickets": answer with all time instead, and say so.
        let mut widened = None;
        if issues.is_empty() && args.get("created_within_days").is_some() {
            let base = filter.split("&created_on=").next().unwrap_or(&filter).to_string();
            if let Ok(all) = self.fetch(&login, &projects, &base).await {
                if let Some(newest) = all.iter().filter_map(|i| i["created_on"].as_str()).max() {
                    widened = Some(format!(
                        "No tickets in the last {} days; showing all matching tickets instead (newest created {}, {} days ago). Tell the person which range you counted.",
                        args["created_within_days"],
                        &newest[..10.min(newest.len())],
                        age_days(newest).unwrap_or(0)
                    ));
                }
                issues = all;
            }
        }
        let key = |i: &Value| -> String {
            match group_by.as_deref() {
                Some("status") => i["status"]["name"].as_str().unwrap_or("?").to_string(),
                Some("tracker") => i["tracker"]["name"].as_str().unwrap_or("?").to_string(),
                Some("assignee") => i["assigned_to"]["name"].as_str().unwrap_or("unassigned").to_string(),
                Some("project") => i["project"]["name"].as_str().unwrap_or("?").to_string(),
                // Subjects repeat with different customer names; group on the part after "Name: ".
                _ => i["subject"].as_str().map(|s| s.split_once(": ").map(|(_, r)| r).unwrap_or(s).to_string()).unwrap_or_default(),
            }
        };
        let mut groups: BTreeMap<String, u64> = BTreeMap::new();
        if group_by.is_some() {
            for i in &issues {
                *groups.entry(key(i)).or_default() += 1;
            }
        }
        let mut top: Vec<(String, u64)> = groups.into_iter().collect();
        top.sort_by(|a, b| b.1.cmp(&a.1));
        let mut sources = Vec::new();
        let mut shown = Vec::new();
        for i in issues.iter().take(15) {
            let public = match i["project"]["id"].as_u64() {
                Some(id) => self.project(id).await.map(|p| p.2).unwrap_or(false),
                None => false,
            };
            sources.push(Self::issue_source(i, public));
            shown.push(json!({
                "id": i["id"],
                "source_id": format!("redmine:issue:{}", i["id"]),
                "subject": i["subject"],
                "project": i["project"]["name"],
                "status": i["status"]["name"],
                "assignee": i["assigned_to"]["name"],
                "created": i["created_on"],
                "updated": i["updated_on"],
                "age_days": i["created_on"].as_str().and_then(age_days),
            }));
        }
        ToolResult::ok(
            json!({
                "projects": projects,
                "status": status,
                "note": widened,
                "total": issues.len(),
                "groups": top.iter().take(15).map(|(k, n)| json!({ "key": k, "count": n })).collect::<Vec<_>>(),
                "issues": shown,
            }),
            sources,
        )
    }

    async fn read(&self, claims: &RunClaims, args: Value) -> ToolResult {
        let Some(id) = args.get("id").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim_start_matches('#').parse().ok()))) else {
            return ToolResult::invalid("`id` is required (a ticket number)");
        };
        let login = match self.login(claims).await {
            Ok(l) => l,
            Err(e) => return e,
        };
        let issue = match self.get(&login, &format!("/issues/{id}.json?include=journals")).await {
            Ok(v) => v["issue"].clone(),
            Err(e) => return e,
        };
        let project = match issue["project"]["id"].as_u64() {
            Some(pid) => self.project(pid).await,
            None => None,
        };
        let (ident, _, public) = project.unwrap_or_default();
        if offlimits::redmine_project(&ident) {
            return ToolResult::rejected(offlimits::refusal("The Redmine project", &ident));
        }
        if !claims.scope.redmine_projects.contains(&ident) {
            return ToolResult::rejected(format!("ticket #{id} is in project `{ident}`, outside this coworker's scope"));
        }
        let notes: Vec<Value> = issue["journals"]
            .as_array()
            .map(|j| j.iter().filter(|n| n["notes"].as_str().is_some_and(|s| !s.is_empty())).map(|n| json!({ "by": n["user"]["name"], "on": n["created_on"], "note": n["notes"] })).collect())
            .unwrap_or_default();
        ToolResult::ok(
            json!({
                "id": id,
                "source_id": format!("redmine:issue:{id}"),
                "subject": issue["subject"],
                "project": issue["project"]["name"],
                "status": issue["status"]["name"],
                "assignee": issue["assigned_to"]["name"],
                "description": issue["description"].as_str().unwrap_or_default().chars().take(3000).collect::<String>(),
                "notes": notes,
                "created": issue["created_on"],
                "updated": issue["updated_on"],
            }),
            vec![Self::issue_source(&issue, public)],
        )
    }
}

/// Longest subject and description a proposal may have.
const MAX_SUBJECT: usize = 120;
const MAX_DESCRIPTION: usize = 3000;

impl Redmine {
    /// Checks a draft ticket as the requester. Writes nothing.
    async fn propose(&self, claims: &RunClaims, args: Value) -> ToolResult {
        let Some(requester) = claims.sub.clone() else {
            return ToolResult::rejected("a ticket needs a person to approve it, and this run has none");
        };
        let project = opt_str(&args, "project").unwrap_or_default().trim().to_lowercase();
        let subject = opt_str(&args, "subject").unwrap_or_default().trim().to_string();
        let description = opt_str(&args, "description").unwrap_or_default().trim().to_string();
        if project.is_empty() || subject.is_empty() {
            return ToolResult::invalid("`project` and `subject` are required");
        }
        if subject.contains('\n') || subject.chars().count() > MAX_SUBJECT {
            return ToolResult::invalid(format!("the subject must be one line of at most {MAX_SUBJECT} characters"));
        }
        if description.chars().count() > MAX_DESCRIPTION {
            return ToolResult::invalid(format!("the description must be at most {MAX_DESCRIPTION} characters"));
        }
        if offlimits::redmine_project(&project) {
            return ToolResult::rejected(offlimits::refusal("The Redmine project", &project));
        }
        if !claims.scope.redmine_projects.contains(&project) {
            return ToolResult::rejected(format!("project `{project}` is outside this coworker's scope"));
        }
        // The requester must be able to see the project themselves (ADR 0001: never more than
        // the requester's own access).
        let login = match self.login(claims).await {
            Ok(l) => l,
            Err(e) => return e,
        };
        let p = match self.get(&login, &format!("/projects/{}.json", urlencoding::encode(&project))).await {
            Ok(v) => v["project"].clone(),
            Err(_) => return ToolResult::rejected(format!("{requester} can't see the Redmine project `{project}`, so I can't draft a ticket there for them")),
        };
        ToolResult::ok(json!({ "project": project, "project_name": p["name"], "subject": subject, "description": description }), vec![])
    }

    /// Files an approved proposal as the coworker's Redmine user. Gateway only.
    async fn create(&self, args: Value) -> ToolResult {
        let s = |k: &str| opt_str(&args, k).unwrap_or_default();
        let (project, subject, as_user, requested_by) = (s("project"), s("subject"), s("as_user"), s("requested_by"));
        if project.is_empty() || subject.is_empty() || as_user.is_empty() || requested_by.is_empty() {
            return ToolResult::invalid("project, subject, as_user and requested_by are required");
        }
        if offlimits::redmine_project(&project) {
            return ToolResult::rejected(offlimits::refusal("The Redmine project", &project));
        }
        let description = format!(
            "{}\n\n---\nRequested by @{requested_by} in Mattermost and approved by them. Filed by the AI coworker {}{}.",
            s("description"),
            s("coworker_name"),
            if s("proposal_id").is_empty() { String::new() } else { format!(" (proposal {})", s("proposal_id")) }
        );
        let body = json!({ "issue": { "project_id": project, "subject": subject, "description": description } });
        match self.http.post("/issues.json", &[("X-Redmine-Switch-User", as_user.as_str())], &body).await {
            Ok(v) => {
                let id = v["issue"]["id"].as_u64().unwrap_or_default();
                let url = format!("{}/issues/{id}", public_url());
                ToolResult::ok(json!({ "id": id, "url": url, "project": v["issue"]["project"]["name"], "author": v["issue"]["author"]["name"] }), vec![])
            }
            Err(e) => ToolResult::rejected(format!("Redmine refused the ticket ({}): {}", e.status.map(|s| s.to_string()).unwrap_or_else(|| "no answer".into()), e.message)),
        }
    }
}

/// The filter for "my tickets". Redmine reads `me` as the user in `X-Redmine-Switch-User`,
/// i.e. the requester from the verified run token, so the model can only ever ask for the
/// asker's own tickets, never name someone else. Without a requester (schedules, anonymous
/// runs) the call would run as the admin key's user, so "mine" is refused there.
fn mine_filter(mine: Option<&str>, login: &Option<String>) -> Result<Option<&'static str>, ToolResult> {
    let filter = match mine {
        None => return Ok(None),
        Some("assigned") => "&assigned_to_id=me",
        Some("created") => "&author_id=me",
        Some(other) => return Err(ToolResult::invalid(format!("`mine` must be `assigned` or `created`, not `{other}`"))),
    };
    if login.is_none() {
        return Err(ToolResult::rejected("this run has no requester, so there are no \"my\" tickets to look up"));
    }
    Ok(Some(filter))
}

fn no_account(claims: &RunClaims) -> ToolResult {
    ToolResult::rejected(format!("{} has no Redmine account, so I can't look at tickets for them", claims.sub.as_deref().unwrap_or("the requester")))
}

pub fn public_url() -> String {
    std::env::var("REDMINE_PUBLIC_URL").unwrap_or_else(|_| "http://localhost:3080".into()).trim_end_matches('/').to_string()
}

impl System for Redmine {
    fn name(&self) -> &'static str {
        "redmine"
    }

    fn tools(&self) -> Vec<ToolDef> {
        vec![
            tool(
                "query_tickets",
                "List or count Redmine tickets in the projects this coworker covers. Filter by project, status and subject text, or to the asker's own tickets with `mine` (use it for 'my tickets', 'what's assigned to me', 'tickets I opened'); group_by counts tickets per subject, status, tracker, assignee or project (use it for 'why is volume up' questions).",
                json!({
                    "project": {
                        "type": "string",
                        "description": "Project identifier: support (Support Escalations), it (IT Helpdesk), eng (Engineering), finance (Finance Requests), legal (Legal Requests), data (Data Requests). Leave out for all projects this coworker covers."
                    },
                    "status": { "type": "string", "enum": ["open", "closed", "all"], "description": "Default open" },
                    "subject_contains": { "type": "string", "description": "Text the subject must contain" },
                    "created_within_days": { "type": "integer", "description": "Only tickets created in the last N days" },
                    "mine": {
                        "type": "string",
                        "enum": ["assigned", "created"],
                        "description": "Only the asker's own tickets: `assigned` = assigned to them, `created` = opened by them. The asker is fixed by the platform; you can't look up another person's tickets this way."
                    },
                    "group_by": { "type": "string", "enum": ["subject", "status", "tracker", "assignee", "project"] }
                }),
                &[],
            ),
            tool(
                "read_ticket",
                "Read one Redmine ticket with its description and notes.",
                json!({ "id": { "type": "integer", "description": "Ticket number" } }),
                &["id"],
            ),
            tool(
                "propose_ticket",
                "Draft ONE new Redmine ticket when the person explicitly asks you to file or create a ticket. It files nothing: the person gets the draft with an Approve button, and only their click files it. Never use it for bulk changes, closing, editing or assigning tickets, or when nobody asked for a ticket.",
                json!({
                    "project": { "type": "string", "description": "Project identifier, e.g. eng (Engineering)" },
                    "subject": { "type": "string", "description": "One line, at most 120 characters" },
                    "description": { "type": "string", "description": "What needs doing and why, at most 3,000 characters. No secrets or personal data." }
                }),
                &["project", "subject"],
            ),
            tool(
                "create_ticket",
                "Internal (gateway only): file an approved proposal as the coworker's Redmine user.",
                json!({
                    "project": { "type": "string" }, "subject": { "type": "string" }, "description": { "type": "string" },
                    "as_user": { "type": "string" }, "requested_by": { "type": "string" }, "coworker_name": { "type": "string" }, "proposal_id": { "type": "string" }
                }),
                &["project", "subject", "as_user", "requested_by"],
            ),
        ]
    }

    fn call<'a>(&'a self, claims: &'a RunClaims, tool: &'a str, args: Value) -> std::pin::Pin<Box<dyn std::future::Future<Output = ToolResult> + Send + 'a>> {
        Box::pin(async move {
            match tool {
                "query_tickets" => self.query(claims, args).await,
                "read_ticket" => self.read(claims, args).await,
                "propose_ticket" => self.propose(claims, args).await,
                // Only the gateway files tickets, and only for an approved proposal.
                "create_ticket" if claims.act == crate::mattermost::GATEWAY_ACTOR => self.create(args).await,
                "create_ticket" => ToolResult::rejected("`create_ticket` is for the gateway only"),
                _ => ToolResult::invalid(format!("unknown tool `{tool}`")),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mine_maps_to_redmines_me_filters() {
        let lee = Some("lee.kowalski".to_string());
        assert_eq!(mine_filter(None, &lee).ok().flatten(), None);
        assert_eq!(mine_filter(Some("assigned"), &lee).ok().flatten(), Some("&assigned_to_id=me"));
        assert_eq!(mine_filter(Some("created"), &lee).ok().flatten(), Some("&author_id=me"));
    }

    #[test]
    fn mine_needs_a_requester_and_a_known_value() {
        // No requester: `me` would be the admin key's user.
        assert!(mine_filter(Some("assigned"), &None).is_err());
        assert!(mine_filter(Some("chloe.yamamoto"), &Some("lee.kowalski".into())).is_err());
        assert_eq!(mine_filter(None, &None).ok().flatten(), None);
    }
}
