//! One ticket: read it, check a draft (`propose_ticket`), file an approved one (`create_ticket`).

use super::{Redmine, check_project};
use crate::Reply;
use crate::args::{id_arg, opt_str};
use coworker_core::mcp::ToolResult;
use coworker_core::offlimits;
use coworker_core::token::RunClaims;
use serde_json::{Value, json};

/// Longest subject and description a proposal may have.
const MAX_SUBJECT: usize = 120;
const MAX_DESCRIPTION: usize = 3000;

impl Redmine {
    pub(super) async fn read(&self, claims: &RunClaims, args: Value) -> Reply {
        let id = id_arg(&args, "id").ok_or_else(|| ToolResult::invalid("`id` is required (a ticket number)"))?;
        let login = self.login(claims).await?;
        let issue = self.get(&login, &format!("/issues/{id}.json?include=journals")).await?["issue"].clone();
        let project = self.project_of(&issue).await.unwrap_or_default();
        if offlimits::redmine_project(&project.identifier) {
            return Err(ToolResult::rejected(offlimits::refusal("The Redmine project", &project.identifier)));
        }
        if !claims.scope.redmine_projects.contains(&project.identifier) {
            return Err(ToolResult::rejected(format!("ticket #{id} is in project `{}`, outside this coworker's scope", project.identifier)));
        }
        Ok(ToolResult::ok(
            json!({
                "id": id,
                "source_id": format!("redmine:issue:{id}"),
                "subject": issue["subject"],
                "project": issue["project"]["name"],
                "status": issue["status"]["name"],
                "assignee": issue["assigned_to"]["name"],
                "description": issue["description"].as_str().unwrap_or_default().chars().take(3000).collect::<String>(),
                "notes": notes(&issue),
                "created": issue["created_on"],
                "updated": issue["updated_on"],
            }),
            vec![self.issue_source(&issue, project.is_public)],
        ))
    }

    /// Checks a draft ticket as the requester. Writes nothing.
    pub(super) async fn propose(&self, claims: &RunClaims, args: Value) -> Reply {
        let requester = claims.sub.clone().ok_or_else(|| ToolResult::rejected("a ticket needs a person to approve it, and this run has none"))?;
        let draft = Draft::from_args(&args)?;
        check_project(claims, &draft.project)?;
        // The requester must be able to see the project themselves (ADR 0001: never more than
        // the requester's own access).
        let login = self.login(claims).await?;
        let project = self
            .get(&login, &format!("/projects/{}.json", urlencoding::encode(&draft.project)))
            .await
            .map_err(|_| ToolResult::rejected(format!("{requester} can't see the Redmine project `{}`, so I can't draft a ticket there for them", draft.project)))?;
        Ok(ToolResult::ok(json!({ "project": draft.project, "project_name": project["project"]["name"], "subject": draft.subject, "description": draft.description }), vec![]))
    }

    /// Files an approved proposal as the coworker's Redmine user. Gateway only.
    pub(super) async fn create(&self, args: Value) -> Reply {
        let s = |k: &str| opt_str(&args, k).unwrap_or_default();
        let (project, subject, as_user, requested_by) = (s("project"), s("subject"), s("as_user"), s("requested_by"));
        if project.is_empty() || subject.is_empty() || as_user.is_empty() || requested_by.is_empty() {
            return Err(ToolResult::invalid("project, subject, as_user and requested_by are required"));
        }
        if offlimits::redmine_project(&project) {
            return Err(ToolResult::rejected(offlimits::refusal("The Redmine project", &project)));
        }
        let proposal = if s("proposal_id").is_empty() { String::new() } else { format!(" (proposal {})", s("proposal_id")) };
        let description = format!("{}\n\n---\nRequested by @{requested_by} in Mattermost and approved by them. Filed by the AI coworker {}{proposal}.", s("description"), s("coworker_name"));
        let body = json!({ "issue": { "project_id": project, "subject": subject, "description": description } });
        let filed = self.http.post("/issues.json", &[("X-Redmine-Switch-User", as_user.as_str())], &body).await.map_err(|e| {
            ToolResult::rejected(format!("Redmine refused the ticket ({}): {}", e.status.map(|s| s.to_string()).unwrap_or_else(|| "no answer".into()), e.message))
        })?;
        let id = filed["issue"]["id"].as_u64().unwrap_or_default();
        Ok(ToolResult::ok(json!({ "id": id, "url": format!("{}/issues/{id}", self.public_url), "project": filed["issue"]["project"]["name"], "author": filed["issue"]["author"]["name"] }), vec![]))
    }
}

/// A proposed ticket, checked for shape.
struct Draft {
    project: String,
    subject: String,
    description: String,
}

impl Draft {
    fn from_args(args: &Value) -> Result<Self, ToolResult> {
        let s = |k: &str| opt_str(args, k).unwrap_or_default();
        let draft = Draft { project: s("project").to_lowercase(), subject: s("subject"), description: s("description") };
        if draft.project.is_empty() || draft.subject.is_empty() {
            return Err(ToolResult::invalid("`project` and `subject` are required"));
        }
        if draft.subject.contains('\n') || draft.subject.chars().count() > MAX_SUBJECT {
            return Err(ToolResult::invalid(format!("the subject must be one line of at most {MAX_SUBJECT} characters")));
        }
        if draft.description.chars().count() > MAX_DESCRIPTION {
            return Err(ToolResult::invalid(format!("the description must be at most {MAX_DESCRIPTION} characters")));
        }
        Ok(draft)
    }
}

/// The ticket's notes (journal entries with text), oldest first.
fn notes(issue: &Value) -> Vec<Value> {
    let journals = issue["journals"].as_array().into_iter().flatten();
    journals.filter(|n| n["notes"].as_str().is_some_and(|s| !s.is_empty())).map(|n| json!({ "by": n["user"]["name"], "on": n["created_on"], "note": n["notes"] })).collect()
}
