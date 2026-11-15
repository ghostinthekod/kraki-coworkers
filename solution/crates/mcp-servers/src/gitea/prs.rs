//! Pull requests: all, one repository's, or the asker's own.

use super::{Gitea, ORG};
use crate::Reply;
use crate::args::opt_str;
use crate::text::age_days;
use coworker_core::mcp::ToolResult;
use coworker_core::source::{PRIVATE, Source};
use coworker_core::token::RunClaims;
use serde_json::{Value, json};

impl Gitea {
    pub(super) async fn list_prs(&self, claims: &RunClaims, args: Value) -> Reply {
        let login = self.login(claims).await?;
        let state = state_param(opt_str(&args, "state").as_deref())?;
        let mine = mine_param(opt_str(&args, "mine").as_deref(), &login)?;
        let repo = opt_str(&args, "repo").map(|r| r.trim_start_matches(&format!("{ORG}/")).to_string());
        let prs = self.get(&login, &prs_path(repo.as_deref(), state, mine)).await?;
        let mut items = Vec::new();
        let mut sources = Vec::new();
        for p in prs.as_array().into_iter().flatten() {
            let repo_name = p["repository"]["full_name"].as_str().or(p["base"]["repo"]["full_name"].as_str()).unwrap_or_default();
            // The cross-repository search can't filter on one repository: done here.
            if let (Some(r), Some(_)) = (&repo, mine)
                && repo_name != format!("{ORG}/{r}")
            {
                continue;
            }
            let (item, source) = pr(p, repo_name);
            items.push(item);
            sources.push(source);
        }
        Ok(ToolResult::ok(json!({ "state": state, "mine": mine, "pull_requests": items, "count": items.len() }), sources))
    }
}

fn state_param(state: Option<&str>) -> Result<&'static str, ToolResult> {
    match state {
        None | Some("open") => Ok("open"),
        Some("closed") => Ok("closed"),
        Some("all") => Ok("all"),
        Some(other) => Err(ToolResult::invalid(format!("`state` must be open, closed or all, not `{other}`"))),
    }
}

/// One repository's pulls, or the cross-repository search (which knows "mine").
fn prs_path(repo: Option<&str>, state: &str, mine: Option<&str>) -> String {
    match (repo, mine) {
        (Some(r), None) => format!("/api/v1/repos/{ORG}/{r}/pulls?state={state}&sort=recentupdate&limit=50"),
        (_, m) => format!("/api/v1/repos/issues/search?type=pulls&state={state}&owner={ORG}&limit=50{}", m.map(|m| format!("&{m}")).unwrap_or_default()),
    }
}

/// A pull request as the model sees it, and its source.
fn pr(p: &Value, repo: &str) -> (Value, Source) {
    let created = p["created_at"].as_str().unwrap_or_default();
    let id = format!("gitea:pr:{repo}#{}", p["number"]);
    let merged = p["merged"].as_bool() == Some(true) || p["pull_request"]["merged"].as_bool() == Some(true);
    let item = json!({
        "id": id,
        "repository": repo,
        "number": p["number"],
        "title": p["title"],
        "author": p["user"]["login"],
        "state": if merged { "merged" } else { p["state"].as_str().unwrap_or("open") },
        "opened": created,
        "updated": p["updated_at"],
        "open_for_days": age_days(created),
    });
    let source = Source {
        id,
        system: "gitea".into(),
        url: p["html_url"].as_str().unwrap_or_default().to_string(),
        title: format!("{repo} PR #{}: {}", p["number"], p["title"].as_str().unwrap_or_default()),
        updated_at: p["updated_at"].as_str().map(str::to_string),
        restriction: PRIVATE.into(),
        stale: false,
    };
    (item, source)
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
}
