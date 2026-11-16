//! Who owns a service (CODEOWNERS) and where its runbook is.

use super::{Gitea, ORG, repo_arg};
use crate::Reply;
use coworker_core::mcp::ToolResult;
use coworker_core::source::Source;
use coworker_core::token::RunClaims;
use serde_json::{Value, json};

/// The repository docs `find_runbook` returns in full.
const RUNBOOK_DOCS: [&str; 2] = ["docs/runbook.md", "docs/credentials.md"];
/// A team's members listed one by one; a bigger team is only counted.
const MEMBERS_SHOWN: usize = 20;
/// People named as recently active in a repository.
const ACTIVE_SHOWN: usize = 8;

impl Gitea {
    pub(super) async fn who_owns(&self, claims: &RunClaims, args: Value) -> Reply {
        let service = repo_arg(&args, "service")?.to_lowercase();
        let login = self.login(claims).await?;
        let text = self.raw(&login, &service, "CODEOWNERS").await?;
        let owners = codeowners(&text);
        let teams = self.teams(&login, &owners).await;
        let updated = self.last_change(&login, &service, "CODEOWNERS").await;
        let active = self.recently_active(&login, &service).await;
        Ok(ToolResult::ok(
            json!({
                "service": service,
                "repository": format!("{ORG}/{service}"),
                "owners": owners,
                "codeowners_notes": codeowners_notes(&text),
                "teams": teams,
                "recently_active": active,
                "note": "CODEOWNERS is the source of truth for ownership; the team's Mattermost channel has the same name as the team. For a reviewer or someone to ask, name the team's members if listed, else the people recently active in the repository, and the team's channel."
            }),
            vec![self.file_source(&service, "CODEOWNERS", updated)],
        ))
    }

    /// Whether each owner is a team in Gitea, with its Mattermost channel and members. Team names
    /// aren't sensitive: checked with the platform's own access, since team search depends on org
    /// visibility the requester may not have. Members are read as the requester: Gitea shows them
    /// only to the team's own members (ADR 0001).
    async fn teams(&self, login: &Option<String>, owners: &[String]) -> Vec<Value> {
        let mut teams = Vec::new();
        for o in owners {
            let Ok(found) = self.get(&None, &format!("/api/v1/orgs/{ORG}/teams/search?q={}", urlencoding::encode(o))).await else { continue };
            let team = found["data"].as_array().and_then(|d| d.iter().find(|t| t["name"].as_str() == Some(o)).cloned());
            let mut entry = json!({ "team": o, "exists_in_gitea": team.is_some(), "mattermost_channel": o });
            if let Some(id) = team.as_ref().and_then(|t| t["id"].as_u64()) {
                entry["members"] = self.get(login, &format!("/api/v1/teams/{id}/members?limit={MEMBERS_SHOWN}")).await.map_or_else(|_| json!("not visible to the asker (Gitea shows a team's members to its own members)"), |m| members(&m));
            }
            teams.push(entry);
        }
        teams
    }

    /// Who committed or opened pull requests in the repository lately, newest first: readable by
    /// anyone who can read the repository.
    async fn recently_active(&self, login: &Option<String>, repo: &str) -> Vec<Value> {
        let commits = self.get(login, &format!("/api/v1/repos/{ORG}/{repo}/commits?limit=10&stat=false&files=false")).await.unwrap_or_default();
        let pulls = self.get(login, &format!("/api/v1/repos/{ORG}/{repo}/pulls?state=all&sort=recentupdate&limit=10")).await.unwrap_or_default();
        active_people(&commits, &pulls)
    }

    /// One call for "is there a runbook for X": the repository's runbook and credentials docs in
    /// full. Small models rarely chain list_repo_files and read_repo_file on their own (P1 evals
    /// C1, C2, C5), and the wiki's Service Catalog is often out of date about where runbooks live.
    pub(super) async fn find_runbook(&self, claims: &RunClaims, args: Value) -> Reply {
        let repo = repo_arg(&args, "service")?;
        let login = self.login(claims).await?;
        if self.get(&login, &format!("/api/v1/repos/{ORG}/{repo}")).await.is_err() {
            // Not an error for the model: the runbook may still be in the wiki (eval P5).
            let note = format!("No repository named `{repo}` is visible to the requester. Search the wiki for 'Runbook: {repo}' (search_docs) before answering.");
            return Ok(ToolResult::ok(json!({ "repository": null, "files": [], "note": note }), vec![]));
        }
        let docs = self.doc_files(&login, &repo).await;
        let (files, sources) = self.read_runbook_docs(&login, &repo, &docs).await;
        let note = runbook_note(&repo, &files);
        Ok(ToolResult::ok(json!({ "repository": format!("{ORG}/{repo}"), "files": files, "other_docs": docs, "note": note }), sources))
    }

    /// The files in the repository's docs/ directory.
    async fn doc_files(&self, login: &Option<String>, repo: &str) -> Vec<String> {
        let listing = self.get(login, &format!("/api/v1/repos/{ORG}/{repo}/contents/docs")).await.ok();
        let entries = listing.as_ref().and_then(Value::as_array).cloned().unwrap_or_default();
        entries.iter().filter(|e| e["type"] == "file").filter_map(|e| e["path"].as_str().map(str::to_string)).collect()
    }

    /// The runbook docs that exist, in full (up to 6,000 characters each), and their sources.
    async fn read_runbook_docs(&self, login: &Option<String>, repo: &str, docs: &[String]) -> (Vec<Value>, Vec<Source>) {
        let (mut files, mut sources) = (Vec::new(), Vec::new());
        for path in RUNBOOK_DOCS.iter().filter(|p| docs.iter().any(|d| d == *p)) {
            let Ok(text) = self.raw(login, repo, path).await else { continue };
            let updated = self.last_change(login, repo, path).await;
            let src = self.file_source(repo, path, updated.clone());
            files.push(json!({ "path": path, "source_id": src.id, "updated_at": updated, "content": text.chars().take(6000).collect::<String>() }));
            sources.push(src);
        }
        (files, sources)
    }
}

/// The owners in CODEOWNERS (every name after a path), without `@` and the org prefix.
fn codeowners(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .flat_map(|l| l.split_whitespace().skip(1))
        .map(|o| o.trim_start_matches('@').trim_start_matches(&format!("{ORG}/")).to_string())
        .collect()
}

/// A team's members as `Full Name (login)`; a page that came back full is a big team, so
/// listing a few would mislead.
fn members(list: &Value) -> Value {
    let people: Vec<String> = list.as_array().into_iter().flatten().map(person).collect();
    if people.len() >= MEMBERS_SHOWN {
        return json!(format!("{MEMBERS_SHOWN} or more people; ask in the team's channel"));
    }
    json!(people)
}

/// `Full Name (login)`, or the login alone.
fn person(user: &Value) -> String {
    let login = user["login"].as_str().unwrap_or("?");
    match user["full_name"].as_str().filter(|n| !n.is_empty()) {
        Some(name) => format!("{name} ({login})"),
        None => login.to_string(),
    }
}

/// Commit authors and pull request authors, each person once (by name), commits first.
fn active_people(commits: &Value, pulls: &Value) -> Vec<Value> {
    let committers = commits.as_array().into_iter().flatten().map(|c| (c["commit"]["author"]["name"].as_str().unwrap_or_default(), c["author"]["login"].as_str(), "committed", &c["commit"]["author"]["date"]));
    let authors = pulls.as_array().into_iter().flatten().map(|p| {
        let login = p["user"]["login"].as_str();
        (p["user"]["full_name"].as_str().filter(|n| !n.is_empty()).or(login).unwrap_or_default(), login, "opened a pull request", &p["created_at"])
    });
    let mut seen: Vec<String> = Vec::new();
    let mut people = Vec::new();
    for (name, login, did, at) in committers.chain(authors) {
        if name.is_empty() || seen.contains(&name.to_lowercase()) || people.len() >= ACTIVE_SHOWN {
            continue;
        }
        seen.push(name.to_lowercase());
        let who = match login.filter(|l| *l != name) {
            Some(l) => format!("{name} ({l})"),
            None => name.to_string(),
        };
        people.push(json!({ "person": who, "last": did, "at": at }));
    }
    people
}

/// CODEOWNERS comments, such as former owners.
fn codeowners_notes(text: &str) -> Vec<String> {
    text.lines().filter_map(|l| l.trim_start().strip_prefix('#')).map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect()
}

/// What the model should do next: answer from the runbook, or search the wiki.
fn runbook_note(repo: &str, files: &[Value]) -> String {
    let has_runbook = files.iter().any(|f| f["path"] == "docs/runbook.md");
    match (has_runbook, files.is_empty()) {
        (true, _) => format!("docs/runbook.md exists: answer from its content and cite it. Also search the wiki for 'Runbook: {repo}' (search_docs): a wiki page may add to it or contradict it."),
        (false, false) => format!("There is no docs/runbook.md in the repository. Search the wiki next for 'Runbook: {repo}' (search_docs): the runbook may live there. Answer only from what you read; don't invent steps."),
        (false, true) => format!("{ORG}/{repo} has no docs/runbook.md or docs/credentials.md. Search the wiki next for 'Runbook: {repo}' (search_docs) before saying there is no runbook."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codeowners_gives_owners_and_notes() {
        let text = "# Formerly owned by team-payments\n* @foo/team-eng-api-gateway\n/docs/ @lee.kowalski\n";
        assert_eq!(codeowners(text), vec!["team-eng-api-gateway", "lee.kowalski"]);
        assert_eq!(codeowners_notes(text), vec!["Formerly owned by team-payments"]);
    }

    #[test]
    fn members_are_named_and_a_big_team_is_only_counted() {
        let six = json!([{ "login": "leila.petrov", "full_name": "Leila Petrov" }, { "login": "sage.sato", "full_name": "" }]);
        assert_eq!(members(&six), json!(["Leila Petrov (leila.petrov)", "sage.sato"]));
        let big = Value::Array((0..MEMBERS_SHOWN).map(|n| json!({ "login": format!("p{n}") })).collect());
        assert!(members(&big).as_str().unwrap().contains("or more"));
    }

    #[test]
    fn recently_active_people_appear_once_commits_first() {
        let commits = json!([
            { "author": { "login": "noa.moreau" }, "commit": { "author": { "name": "Noa Moreau", "date": "2026-05-04" } } },
            { "author": null, "commit": { "author": { "name": "Noa Moreau", "date": "2025-04-07" } } }
        ]);
        let pulls = json!([{ "user": { "login": "leila.petrov", "full_name": "Leila Petrov" }, "created_at": "2026-09-29" }, { "user": { "login": "noa.moreau", "full_name": "Noa Moreau" }, "created_at": "2026-01-01" }]);
        let people = active_people(&commits, &pulls);
        let names: Vec<&str> = people.iter().map(|p| p["person"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["Noa Moreau (noa.moreau)", "Leila Petrov (leila.petrov)"]);
        assert_eq!(people[1]["last"], "opened a pull request");
    }
}
