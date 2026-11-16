//! `query_tickets`: list or count tickets, as the requester.

use super::{Redmine, check_project};
use crate::Reply;
use crate::args::opt_str;
use crate::text::{age_days, day};
use coworker_core::mcp::ToolResult;
use coworker_core::source::{PRIVATE, PUBLIC, Source};
use coworker_core::token::RunClaims;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Tickets shown one by one; the rest are only counted.
const SHOWN: usize = 15;

/// The `status` argument as Redmine's `status_id`, and as the person asked for it.
struct Status {
    /// `open`, `closed`, `*` or a status id.
    id: String,
    label: String,
}

/// The matching issues: up to 500 per project, and Redmine's own total.
#[derive(Default)]
struct Found {
    issues: Vec<Value>,
    total: u64,
}

impl Redmine {
    pub(super) async fn query(&self, claims: &RunClaims, args: Value) -> Reply {
        let login = self.login(claims).await?;
        let projects = projects(claims, &args)?;
        let status = self.status(opt_str(&args, "status").as_deref()).await?;
        let tracker = self.tracker(opt_str(&args, "tracker").as_deref()).await?;
        let sort = Sort::parse(opt_str(&args, "sort").as_deref())?;
        let filter = filter(&args, &status.id, tracker, sort, &login)?;
        let mut found = self.fetch(&login, &projects, &filter).await?;
        let mut widened = None;
        if let Some(text) = opt_str(&args, "subject_contains").filter(|_| found.issues.is_empty()) {
            (found, widened) = self.any_word(&login, &projects, &filter, &text).await;
        }
        if found.issues.is_empty() && args.get("created_within_days").is_some() {
            (found, widened) = self.all_time(&login, &projects, &filter, &args["created_within_days"]).await;
        }
        sort.across_projects(&mut found.issues);
        if flag(&args, "count_only") {
            let sources = self.list_sources(&projects, &status).await;
            return Ok(ToolResult::ok(counts(&projects, &status, widened, &found), sources));
        }
        let groups = group_counts(&found.issues, opt_str(&args, "group_by").as_deref());
        let (shown, sources) = self.shown(&found.issues).await;
        Ok(ToolResult::ok(
            json!({
                "projects": projects,
                "status": status.label,
                "note": widened,
                "total": found.total,
                "groups": groups.iter().take(SHOWN).map(|(k, n)| json!({ "key": k, "count": n })).collect::<Vec<_>>(),
                "issues": shown,
            }),
            sources,
        ))
    }

    /// Redmine's `status_id` for the argument: open (the default), closed, all, or one status by
    /// name ("In Progress"), looked up in Redmine's statuses.
    async fn status(&self, asked: Option<&str>) -> Result<Status, ToolResult> {
        let id = match asked.unwrap_or("open") {
            "open" => "open".to_string(),
            "closed" => "closed".to_string(),
            "all" | "*" => "*".to_string(),
            name => named_id(&self.get(&None, "/issue_statuses.json").await?, "issue_statuses", name, "ticket status", "open, closed, all or one of")?.to_string(),
        };
        Ok(Status { id, label: asked.unwrap_or("open").to_string() })
    }

    /// Redmine's tracker id for a tracker name (Bug, Feature, Support), if one was asked for.
    async fn tracker(&self, asked: Option<&str>) -> Result<Option<u64>, ToolResult> {
        let Some(name) = asked else { return Ok(None) };
        named_id(&self.get(&None, "/trackers.json").await?, "trackers", name, "tracker", "one of").map(Some)
    }

    /// All issues matching `filter` in the given projects, as the requester (up to 500 per project).
    async fn fetch(&self, login: &Option<String>, projects: &[String], filter: &str) -> Result<Found, ToolResult> {
        let mut found = Found::default();
        for p in projects {
            for offset in (0..500).step_by(100) {
                let page = self.get(login, &format!("/projects/{p}/issues.json?{filter}&limit=100&offset={offset}")).await?;
                found.issues.extend(page["issues"].as_array().cloned().unwrap_or_default());
                let total = page["total_count"].as_u64().unwrap_or(0);
                if offset == 0 {
                    found.total += total;
                }
                if (offset + 100) as u64 >= total {
                    break;
                }
            }
        }
        Ok(found)
    }

    /// An empty date window is usually a too-narrow question ("this week" against old data), not
    /// "no tickets": the issues of all time instead, and a note that says so.
    async fn all_time(&self, login: &Option<String>, projects: &[String], filter: &str, days: &Value) -> (Found, Option<String>) {
        let base = without_param(filter, "created_on");
        let Ok(all) = self.fetch(login, projects, &base).await else { return (Found::default(), None) };
        let note = all.issues.iter().filter_map(|i| i["created_on"].as_str()).max().map(|newest| {
            format!(
                "No tickets in the last {days} days; showing all matching tickets instead (newest created {}, {} days ago). Tell the person which range you counted.",
                day(newest),
                age_days(newest).unwrap_or(0)
            )
        });
        (all, note)
    }

    /// Redmine matches `subject_contains` as one phrase, so "Initech renewal" finds nothing when
    /// the subjects say "Prospect Initech wants…". A phrase that matched nothing is searched word
    /// by word instead, and the note says so.
    async fn any_word(&self, login: &Option<String>, projects: &[String], filter: &str, text: &str) -> (Found, Option<String>) {
        let words = search_words(text);
        if words.len() < 2 {
            return (Found::default(), None);
        }
        let base = without_param(filter, "subject");
        let mut found = Found::default();
        let mut per_word = Vec::new();
        for word in &words {
            let Ok(hits) = self.fetch(login, projects, &format!("{base}&subject=~{}", urlencoding::encode(word))).await else { continue };
            per_word.push(format!("{word} ({})", hits.total));
            for issue in hits.issues {
                if !found.issues.iter().any(|i| i["id"] == issue["id"]) {
                    found.issues.push(issue);
                }
            }
        }
        found.total = found.issues.len() as u64;
        let note = format!("No ticket subject contains \"{text}\" as a phrase; these are the tickets whose subject contains any of its words: {}. Say that you searched the words separately.", per_word.join(", "));
        (found, Some(note))
    }

    /// For a count: each project's ticket list in Redmine, filtered by the status, as the source.
    async fn list_sources(&self, projects: &[String], status: &Status) -> Vec<Source> {
        let mut sources = Vec::new();
        for p in projects {
            let project = self.project_by_identifier(p).await.unwrap_or_default();
            let name = if project.name.is_empty() { p.as_str() } else { project.name.as_str() };
            sources.push(Source {
                id: format!("redmine:tickets:{p}:{}", status.id),
                system: "redmine".into(),
                url: format!("{}/projects/{p}/issues?set_filter=1&status_id={}", self.public_url, ui_status(&status.id)),
                title: format!("{name} tickets, status {}", status.label),
                updated_at: None,
                restriction: if project.is_public { PUBLIC } else { PRIVATE }.into(),
                stale: false,
            });
        }
        sources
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

/// A boolean argument; `"true"` counts too (small models quote it).
fn flag(args: &Value, key: &str) -> bool {
    match args.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

/// The id of the entry with this name in one of Redmine's lists (`issue_statuses`, `trackers`),
/// ignoring case, spaces, `_` and `-` ("in_progress" is "In Progress"). An unknown name lists
/// the real ones.
fn named_id(list: &Value, key: &str, name: &str, what: &str, use_one_of: &str) -> Result<u64, ToolResult> {
    let norm = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let list = list[key].as_array().cloned().unwrap_or_default();
    let found = list.iter().find(|s| s["name"].as_str().is_some_and(|n| norm(n) == norm(name)));
    found.and_then(|s| s["id"].as_u64()).ok_or_else(|| {
        let names: Vec<&str> = list.iter().filter_map(|s| s["name"].as_str()).collect();
        ToolResult::invalid(format!("no {what} `{name}`; use {use_one_of}: {}", names.join(", ")))
    })
}

/// The order tickets come back in.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sort {
    Newest,
    Oldest,
    RecentlyUpdated,
    LeastRecentlyUpdated,
}

impl Sort {
    fn parse(asked: Option<&str>) -> Result<Sort, ToolResult> {
        match asked {
            None | Some("recently_updated") => Ok(Sort::RecentlyUpdated),
            Some("newest") => Ok(Sort::Newest),
            Some("oldest") => Ok(Sort::Oldest),
            Some("least_recently_updated") => Ok(Sort::LeastRecentlyUpdated),
            Some(other) => Err(ToolResult::invalid(format!("`sort` must be newest, oldest, recently_updated or least_recently_updated, not `{other}`"))),
        }
    }

    /// Redmine's `sort` parameter.
    fn param(self) -> &'static str {
        match self {
            Sort::Newest => "created_on:desc",
            Sort::Oldest => "created_on",
            Sort::RecentlyUpdated => "updated_on:desc",
            Sort::LeastRecentlyUpdated => "updated_on",
        }
    }

    /// Redmine sorts each project's page; tickets from several projects are put in one order.
    fn across_projects(self, issues: &mut [Value]) {
        let (field, newest_first) = match self {
            Sort::Newest => ("created_on", true),
            Sort::Oldest => ("created_on", false),
            Sort::RecentlyUpdated => ("updated_on", true),
            Sort::LeastRecentlyUpdated => ("updated_on", false),
        };
        // RFC 3339 dates in UTC compare as text.
        issues.sort_by(|a, b| {
            let order = a[field].as_str().unwrap_or_default().cmp(b[field].as_str().unwrap_or_default());
            if newest_first { order.reverse() } else { order }
        });
    }
}

/// The words of a subject search worth searching alone: three letters or more, not filler.
fn search_words(text: &str) -> Vec<String> {
    const FILLER: [&str; 12] = ["the", "and", "for", "with", "about", "from", "ticket", "tickets", "issue", "issues", "open", "our"];
    let mut words: Vec<String> = Vec::new();
    for w in text.split(|c: char| !c.is_alphanumeric() && c != '-') {
        let lower = w.to_lowercase();
        if w.chars().count() >= 3 && !FILLER.contains(&lower.as_str()) && !words.iter().any(|x| x.to_lowercase() == lower) {
            words.push(w.to_string());
        }
    }
    words
}

/// The query string without one `&key=value` parameter.
fn without_param(filter: &str, key: &str) -> String {
    filter.split('&').filter(|p| !p.starts_with(&format!("{key}="))).collect::<Vec<_>>().join("&")
}

/// `assigned_to_id=!*` for tickets with nobody on them.
fn assignee_filter(assignee: Option<&str>, mine: Option<&str>) -> Result<Option<&'static str>, ToolResult> {
    match (assignee, mine) {
        (None, _) => Ok(None),
        (Some("none"), Some("assigned")) => Err(ToolResult::invalid("`assignee: none` and `mine: assigned` contradict each other")),
        (Some("none"), _) => Ok(Some("&assigned_to_id=!*")),
        (Some(other), _) => Err(ToolResult::invalid(format!("`assignee` can only be `none` (tickets nobody is assigned to), not `{other}`; use `mine` for the asker's own"))),
    }
}

/// The ticket list page's `status_id`: `o`, `c`, `*` or an id.
fn ui_status(id: &str) -> &str {
    match id {
        "open" => "o",
        "closed" => "c",
        other => other,
    }
}

/// A count's result: the total, per status, and per project when there are several.
fn counts(projects: &[String], status: &Status, note: Option<String>, found: &Found) -> Value {
    let rows = |by: &str| {
        group_counts(&found.issues, Some(by)).into_iter().map(|(k, n)| json!({ by: k, "count": n })).collect::<Vec<_>>()
    };
    let by_project = if projects.len() > 1 { rows("project") } else { Vec::new() };
    json!({
        "projects": projects,
        "status": status.label,
        "note": note,
        "total": found.total,
        "by_status": rows("status"),
        "by_project": by_project,
    })
}

/// Redmine's query string for the arguments.
fn filter(args: &Value, status: &str, tracker: Option<u64>, sort: Sort, login: &Option<String>) -> Result<String, ToolResult> {
    let mut filter = format!("status_id={status}&sort={}", sort.param());
    let mine = opt_str(args, "mine");
    if let Some(f) = mine_filter(mine.as_deref(), login)? {
        filter.push_str(f);
    }
    if let Some(f) = assignee_filter(opt_str(args, "assignee").as_deref(), mine.as_deref())? {
        filter.push_str(f);
    }
    if let Some(id) = tracker {
        filter.push_str(&format!("&tracker_id={id}"));
    }
    if let Some(text) = opt_str(args, "subject_contains") {
        filter.push_str(&format!("&subject=~{}", urlencoding::encode(&text)));
    }
    if let Some(days) = args.get("not_updated_for_days").and_then(Value::as_u64) {
        filter.push_str(&format!("&updated_on=%3Ct-{days}"));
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
    use coworker_core::mcp::Outcome;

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
    fn a_status_is_found_by_its_name_in_any_spelling() {
        let statuses = json!({ "issue_statuses": [{ "id": 1, "name": "New" }, { "id": 2, "name": "In Progress" }] });
        let status = |name| named_id(&statuses, "issue_statuses", name, "ticket status", "one of");
        assert_eq!(status("In Progress").ok(), Some(2));
        assert_eq!(status("in_progress").ok(), Some(2));
        assert_eq!(status("new").ok(), Some(1));
        let unknown = status("Blocked").unwrap_err();
        assert!(matches!(unknown.outcome, Outcome::InvalidCall(m) if m.contains("New, In Progress")));
    }

    #[test]
    fn queue_filters_become_redmines_query() {
        let q = |args: Value, tracker, sort| filter(&args, "open", tracker, sort, &Some("lee.kowalski".into())).unwrap();
        assert_eq!(q(json!({}), None, Sort::RecentlyUpdated), "status_id=open&sort=updated_on:desc");
        assert_eq!(q(json!({ "assignee": "none" }), None, Sort::Oldest), "status_id=open&sort=created_on&assigned_to_id=!*");
        assert_eq!(q(json!({ "not_updated_for_days": 30 }), Some(1), Sort::LeastRecentlyUpdated), "status_id=open&sort=updated_on&tracker_id=1&updated_on=%3Ct-30");
        // The all-time retry drops only the date window, not the filters after it.
        let windowed = q(json!({ "created_within_days": 7, "assignee": "none" }), None, Sort::Newest);
        assert_eq!(without_param(&windowed, "created_on"), "status_id=open&sort=created_on:desc&assigned_to_id=!*");
        assert!(assignee_filter(Some("none"), Some("assigned")).is_err());
        assert!(assignee_filter(Some("lee.kowalski"), None).is_err());
        assert!(Sort::parse(Some("by_priority")).is_err());
    }

    #[test]
    fn a_phrase_that_found_nothing_is_searched_word_by_word() {
        assert_eq!(search_words("Initech renewal"), vec!["Initech", "renewal"]);
        assert_eq!(search_words("the open tickets for partner-api"), vec!["partner-api"]);
        assert_eq!(search_words("SSO, sso login"), vec!["SSO", "login"]);
        assert!(search_words("Initech").len() < 2);
        let filter = "status_id=open&sort=updated_on:desc&subject=~Initech%20renewal&assigned_to_id=!*";
        assert_eq!(without_param(filter, "subject"), "status_id=open&sort=updated_on:desc&assigned_to_id=!*");
    }

    #[test]
    fn tickets_from_several_projects_share_one_order() {
        let mut issues = vec![json!({ "created_on": "2026-05-01T00:00:00Z" }), json!({ "created_on": "2026-04-05T00:00:00Z" }), json!({ "created_on": "2026-06-01T00:00:00Z" })];
        Sort::Oldest.across_projects(&mut issues);
        assert_eq!(issues[0]["created_on"], "2026-04-05T00:00:00Z");
        Sort::Newest.across_projects(&mut issues);
        assert_eq!(issues[0]["created_on"], "2026-06-01T00:00:00Z");
    }

    #[test]
    fn a_count_has_the_total_and_the_numbers_per_status_without_tickets() {
        let found = Found {
            issues: vec![json!({ "status": { "name": "In Progress" }, "project": { "name": "Engineering" } }); 3],
            total: 3,
        };
        let status = Status { id: "2".into(), label: "In Progress".into() };
        let one = counts(&["eng".into()], &status, None, &found);
        assert_eq!(one["total"], 3);
        assert_eq!(one["by_status"], json!([{ "status": "In Progress", "count": 3 }]));
        assert_eq!(one["by_project"], json!([]));
        assert!(one.get("issues").is_none());
        let two = counts(&["eng".into(), "it".into()], &status, None, &found);
        assert_eq!(two["by_project"], json!([{ "project": "Engineering", "count": 3 }]));
    }

    #[test]
    fn count_only_may_come_quoted() {
        assert!(flag(&json!({ "count_only": true }), "count_only"));
        assert!(flag(&json!({ "count_only": "true" }), "count_only"));
        assert!(!flag(&json!({ "count_only": false }), "count_only"));
        assert!(!flag(&json!({}), "count_only"));
    }

    #[test]
    fn groups_are_counted_most_first() {
        let issues = vec![json!({ "subject": "Acme: login fails" }), json!({ "subject": "Globex: login fails" }), json!({ "subject": "Initech: slow export" })];
        assert_eq!(group_counts(&issues, Some("subject")), vec![("login fails".to_string(), 2), ("slow export".to_string(), 1)]);
        assert!(group_counts(&issues, None).is_empty());
    }
}
