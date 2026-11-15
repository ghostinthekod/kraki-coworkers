//! `query_tickets`: list or count tickets, as the requester.

use super::{Redmine, check_project};
use crate::Reply;
use crate::args::opt_str;
use crate::text::{age_days, day};
use coworker_core::mcp::ToolResult;
use coworker_core::token::RunClaims;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Tickets shown one by one; the rest are only counted.
const SHOWN: usize = 15;

impl Redmine {
    pub(super) async fn query(&self, claims: &RunClaims, args: Value) -> Reply {
        let login = self.login(claims).await?;
        let projects = projects(claims, &args)?;
        let status = status_param(opt_str(&args, "status").as_deref());
        let filter = filter(&args, status, &login)?;
        let mut issues = self.fetch(&login, &projects, &filter).await?;
        let mut widened = None;
        if issues.is_empty() && args.get("created_within_days").is_some() {
            (issues, widened) = self.all_time(&login, &projects, &filter, &args["created_within_days"]).await;
        }
        let groups = group_counts(&issues, opt_str(&args, "group_by").as_deref());
        let (shown, sources) = self.shown(&issues).await;
        Ok(ToolResult::ok(
            json!({
                "projects": projects,
                "status": status,
                "note": widened,
                "total": issues.len(),
                "groups": groups.iter().take(SHOWN).map(|(k, n)| json!({ "key": k, "count": n })).collect::<Vec<_>>(),
                "issues": shown,
            }),
            sources,
        ))
    }

    /// All issues matching `filter` in the given projects, as the requester (up to 500 per project).
    async fn fetch(&self, login: &Option<String>, projects: &[String], filter: &str) -> Result<Vec<Value>, ToolResult> {
        let mut issues = Vec::new();
        for p in projects {
            for offset in (0..500).step_by(100) {
                let page = self.get(login, &format!("/projects/{p}/issues.json?{filter}&limit=100&offset={offset}")).await?;
                issues.extend(page["issues"].as_array().cloned().unwrap_or_default());
                if (offset + 100) as u64 >= page["total_count"].as_u64().unwrap_or(0) {
                    break;
                }
            }
        }
        Ok(issues)
    }

    /// An empty date window is usually a too-narrow question ("this week" against old data), not
    /// "no tickets": the issues of all time instead, and a note that says so.
    async fn all_time(&self, login: &Option<String>, projects: &[String], filter: &str, days: &Value) -> (Vec<Value>, Option<String>) {
        let base = filter.split("&created_on=").next().unwrap_or(filter);
        let Ok(all) = self.fetch(login, projects, base).await else { return (Vec::new(), None) };
        let note = all.iter().filter_map(|i| i["created_on"].as_str()).max().map(|newest| {
            format!(
                "No tickets in the last {days} days; showing all matching tickets instead (newest created {}, {} days ago). Tell the person which range you counted.",
                day(newest),
                age_days(newest).unwrap_or(0)
            )
        });
        (all, note)
    }

    /// The first tickets in detail, and their sources.
    async fn shown(&self, issues: &[Value]) -> (Vec<Value>, Vec<coworker_core::source::Source>) {
        let mut shown = Vec::new();
        let mut sources = Vec::new();
        for i in issues.iter().take(SHOWN) {
            let public = self.project_of(i).await.is_some_and(|p| p.is_public);
            sources.push(self.issue_source(i, public));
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
        (shown, sources)
    }
}

/// Which projects: the one asked for (must be in scope and not off limits), else all in scope.
fn projects(claims: &RunClaims, args: &Value) -> Result<Vec<String>, ToolResult> {
    match opt_str(args, "project") {
        Some(p) => check_project(claims, &p).map(|()| vec![p]),
        None => Ok(claims.scope.redmine_projects.clone()),
    }
}

fn status_param(status: Option<&str>) -> &'static str {
    match status {
        Some("closed") => "closed",
        Some("all") => "*",
        _ => "open",
    }
}

/// Redmine's query string for the arguments.
fn filter(args: &Value, status: &str, login: &Option<String>) -> Result<String, ToolResult> {
    let mut filter = format!("status_id={status}&sort=updated_on:desc");
    if let Some(f) = mine_filter(opt_str(args, "mine").as_deref(), login)? {
        filter.push_str(f);
    }
    if let Some(text) = opt_str(args, "subject_contains") {
        filter.push_str(&format!("&subject=~{}", urlencoding::encode(&text)));
    }
    if let Some(days) = args.get("created_within_days").and_then(Value::as_u64) {
        filter.push_str(&format!("&created_on=%3E%3Ct-{days}"));
    }
    Ok(filter)
}

/// Tickets per group, most first; none without `group_by`.
fn group_counts(issues: &[Value], group_by: Option<&str>) -> Vec<(String, u64)> {
    let Some(group_by) = group_by else { return Vec::new() };
    let mut groups: BTreeMap<String, u64> = BTreeMap::new();
    for i in issues {
        *groups.entry(group_key(i, group_by)).or_default() += 1;
    }
    let mut top: Vec<(String, u64)> = groups.into_iter().collect();
    top.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    top
}

fn group_key(i: &Value, group_by: &str) -> String {
    let name = |v: &Value, missing: &str| v.as_str().unwrap_or(missing).to_string();
    match group_by {
        "status" => name(&i["status"]["name"], "?"),
        "tracker" => name(&i["tracker"]["name"], "?"),
        "assignee" => name(&i["assigned_to"]["name"], "unassigned"),
        "project" => name(&i["project"]["name"], "?"),
        // Subjects repeat with different customer names; group on the part after "Name: ".
        _ => i["subject"].as_str().map(|s| s.split_once(": ").map(|(_, r)| r).unwrap_or(s).to_string()).unwrap_or_default(),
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

    #[test]
    fn groups_are_counted_most_first() {
        let issues = vec![json!({ "subject": "Acme: login fails" }), json!({ "subject": "Globex: login fails" }), json!({ "subject": "Initech: slow export" })];
        assert_eq!(group_counts(&issues, Some("subject")), vec![("login fails".to_string(), 2), ("slow export".to_string(), 1)]);
        assert!(group_counts(&issues, None).is_empty());
    }
}
