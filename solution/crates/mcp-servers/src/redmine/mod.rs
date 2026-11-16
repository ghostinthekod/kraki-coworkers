//! Redmine: reads as the requester with the admin key and `X-Redmine-Switch-User: <login>`
//! (ADR 0001), so Redmine's own project memberships decide what they see. Off-limits projects
//! (Security, People Ops) are refused here as well as in the gateway (ADR 0006).
//!
//! Writes (phase 5, ADR 0001): `propose_ticket` only checks a draft, as the requester, and
//! writes nothing; the gateway keeps it as a proposal. `create_ticket`, for the gateway only and
//! only after the requester approved, files it as the **coworker's own Redmine user** (a Reporter
//! in its projects), with who asked for it in the ticket.

mod query;
mod tickets;

use crate::args::tool;
use crate::http::Http;
use crate::mattermost::GATEWAY_ACTOR;
use crate::text::day;
use crate::{Reply, System, ToolFuture};
use coworker_core::mcp::{ToolDef, ToolResult};
use coworker_core::offlimits;
use coworker_core::source::{PRIVATE, PUBLIC, Source};
use coworker_core::token::RunClaims;
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::sync::RwLock;

pub struct Config {
    pub url: String,
    /// Where people open Redmine (links in sources).
    pub public_url: String,
    pub api_key: String,
}

/// A Redmine project as the server knows it.
#[derive(Clone, Default)]
struct Project {
    identifier: String,
    name: String,
    is_public: bool,
}

pub struct Redmine {
    http: Http,
    public_url: String,
    /// Identity map slice: email -> Redmine login.
    logins: RwLock<HashMap<String, Option<String>>>,
    /// project id -> project
    projects: RwLock<HashMap<u64, Project>>,
}

impl Redmine {
    pub fn new(cfg: Config) -> Self {
        Redmine { http: Http::new(&cfg.url, vec![("X-Redmine-API-Key".into(), cfg.api_key)]), public_url: cfg.public_url, logins: RwLock::new(HashMap::new()), projects: RwLock::new(HashMap::new()) }
    }

    async fn run(&self, claims: &RunClaims, tool: &str, args: Value) -> Reply {
        match tool {
            "query_tickets" => self.query(claims, args).await,
            "read_ticket" => self.read(claims, args).await,
            "propose_ticket" => self.propose(claims, args).await,
            // Only the gateway files tickets, and only for an approved proposal.
            "create_ticket" if claims.act == GATEWAY_ACTOR => self.create(args).await,
            "create_ticket" => Err(ToolResult::rejected("`create_ticket` is for the gateway only")),
            _ => Err(ToolResult::invalid(format!("unknown tool `{tool}`"))),
        }
    }

    /// The requester's Redmine login; None for a run with no requester.
    async fn login(&self, claims: &RunClaims) -> Result<Option<String>, ToolResult> {
        let Some(email) = claims.email.as_deref().map(str::to_lowercase) else { return Ok(None) };
        if let Some(l) = self.logins.read().await.get(&email) {
            return l.clone().map(Some).ok_or_else(|| no_account(claims));
        }
        let found = self.http.get(&format!("/users.json?name={}&limit=5", urlencoding::encode(&email)), &[]).await;
        let login = found.ok().and_then(|v| v["users"].as_array()?.iter().find(|u| u["mail"].as_str().is_some_and(|m| m.eq_ignore_ascii_case(&email)))?["login"].as_str().map(str::to_string));
        self.logins.write().await.insert(email, login.clone());
        login.map(Some).ok_or_else(|| no_account(claims))
    }

    async fn project(&self, id: u64) -> Option<Project> {
        if let Some(p) = self.projects.read().await.get(&id) {
            return Some(p.clone());
        }
        self.load_projects().await;
        self.projects.read().await.get(&id).cloned()
    }

    /// A project by its identifier (`eng`), if known.
    async fn project_by_identifier(&self, identifier: &str) -> Option<Project> {
        let find = |map: &HashMap<u64, Project>| map.values().find(|p| p.identifier == identifier).cloned();
        if let Some(p) = find(&*self.projects.read().await) {
            return Some(p);
        }
        self.load_projects().await;
        find(&*self.projects.read().await)
    }

    /// Fills the project map from Redmine (as the admin key's user: every project).
    async fn load_projects(&self) {
        let Ok(list) = self.http.get("/projects.json?limit=100", &[]).await else { return };
        let mut map = self.projects.write().await;
        for p in list["projects"].as_array().into_iter().flatten() {
            if let (Some(i), Some(identifier)) = (p["id"].as_u64(), p["identifier"].as_str()) {
                let name = p["name"].as_str().unwrap_or(identifier).to_string();
                map.insert(i, Project { identifier: identifier.to_string(), name, is_public: p["is_public"].as_bool().unwrap_or(false) });
            }
        }
    }

    /// The issue's project, if known.
    async fn project_of(&self, issue: &Value) -> Option<Project> {
        self.project(issue["project"]["id"].as_u64()?).await
    }

    async fn get(&self, login: &Option<String>, path: &str) -> Result<Value, ToolResult> {
        let switch: Vec<(&str, &str)> = login.as_deref().map(|l| vec![("X-Redmine-Switch-User", l)]).unwrap_or_default();
        self.http.get(path, &switch).await.map_err(|e| match e.status {
            Some(404) => ToolResult::rejected("not found, or not visible to the requester in Redmine"),
            Some(403) => ToolResult::rejected("the requester has no access to this in Redmine"),
            _ => ToolResult::rejected(format!("Redmine error: {}", e.message)),
        })
    }

    fn issue_source(&self, i: &Value, public: bool) -> Source {
        Source {
            id: format!("redmine:issue:{}", i["id"]),
            system: "redmine".into(),
            url: format!("{}/issues/{}", self.public_url, i["id"]),
            title: format!("#{} {}", i["id"], i["subject"].as_str().unwrap_or_default()),
            updated_at: i["updated_on"].as_str().map(|d| day(d).to_string()),
            restriction: if public { PUBLIC } else { PRIVATE }.into(),
            stale: false,
        }
    }
}

/// A project the coworker may use: in its scope and not off limits.
fn check_project(claims: &RunClaims, project: &str) -> Result<(), ToolResult> {
    if offlimits::redmine_project(project) {
        return Err(ToolResult::rejected(offlimits::refusal("The Redmine project", project)));
    }
    if !claims.scope.redmine_projects.iter().any(|p| p == project) {
        return Err(ToolResult::rejected(format!("project `{project}` is outside this coworker's scope ({})", claims.scope.redmine_projects.join(", "))));
    }
    Ok(())
}

fn no_account(claims: &RunClaims) -> ToolResult {
    ToolResult::rejected(format!("{} has no Redmine account, so I can't look at tickets for them", claims.sub.as_deref().unwrap_or("the requester")))
}

impl System for Redmine {
    fn name(&self) -> &'static str {
        "redmine"
    }

    fn tools(&self) -> Vec<ToolDef> {
        vec![
            tool(
                "query_tickets",
                "List or count Redmine tickets in the projects this coworker covers. Filter by project, status and subject text, or to the asker's own tickets with `mine` (use it for 'my tickets', 'what's assigned to me', 'tickets I opened'); group_by counts tickets per subject, status, tracker, assignee or project (use it for 'why is volume up' questions). For 'how many' questions set count_only, with status set to the status asked about (e.g. In Progress), and answer with the number. For the queue: assignee none for 'nobody on it', not_updated_for_days for 'stuck' or 'untouched', sort oldest for 'waited longest', tracker for 'bugs only'.",
                json!({
                    "project": {
                        "type": "string",
                        "description": "Project identifier: support (Support Escalations), it (IT Helpdesk), eng (Engineering), finance (Finance Requests), legal (Legal Requests), data (Data Requests). Leave out for all projects this coworker covers."
                    },
                    "status": { "type": "string", "description": "open (the default), closed, all, or one status by name, e.g. New, In Progress, Resolved, Feedback" },
                    "count_only": { "type": "boolean", "description": "Only the numbers: the total and the count per status (and per project), no ticket list. Use it for 'how many' questions." },
                    "subject_contains": { "type": "string", "description": "Text the subject must contain" },
                    "created_within_days": { "type": "integer", "description": "Only tickets created in the last N days" },
                    "not_updated_for_days": { "type": "integer", "description": "Only tickets with no change in the last N days (stuck, untouched)" },
                    "assignee": { "type": "string", "enum": ["none"], "description": "none: only tickets nobody is assigned to" },
                    "tracker": { "type": "string", "description": "Bug, Feature or Support" },
                    "sort": { "type": "string", "enum": ["recently_updated", "least_recently_updated", "newest", "oldest"], "description": "Default recently_updated; oldest for 'waited longest'" },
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

    fn call<'a>(&'a self, claims: &'a RunClaims, tool: &'a str, args: Value) -> ToolFuture<'a> {
        Box::pin(self.run(claims, tool, args))
    }
}
