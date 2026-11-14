//! What the person editing a coworker can access themselves (ADR 0002: no privilege gain by
//! setup). Scope dropdowns list only these, and a save adds nothing outside them. Looked up live,
//! as that person, the same way the MCP servers act as the requester (ADR 0001).
//!
//!   Gitea      an account with the person's email (admin token, user list)
//!   Redmine    projects the person can see (admin key + X-Redmine-Switch-User)
//!   Mattermost channels the person is a member of in this team
//!   BookStack  every employee reads the wiki; the reader role never sees off-limits books

use crate::mm::{Mattermost, User};
use coworker_core::offlimits;
use serde_json::Value;
use std::time::Duration;

#[derive(Clone)]
pub struct Systems {
    http: reqwest::Client,
    gitea: Option<(String, String)>,
    redmine: Option<(String, String)>,
}

#[derive(Clone, Debug, Default)]
pub struct Access {
    pub gitea: bool,
    /// (identifier, name), off-limits projects removed.
    pub redmine_projects: Vec<(String, String)>,
    /// (name, display name), off-limits channels removed.
    pub channels: Vec<(String, String)>,
}

impl Systems {
    pub fn from_env() -> Self {
        let pair = |url: &str, url_default: &str, key: &str| std::env::var(key).ok().filter(|k| !k.is_empty()).map(|k| (std::env::var(url).unwrap_or_else(|_| url_default.into()), k));
        let gitea = pair("GITEA_URL", "http://gitea:3000", "GITEA_TOKEN");
        let redmine = pair("REDMINE_URL", "http://redmine:3000", "REDMINE_API_KEY");
        if gitea.is_none() || redmine.is_none() {
            tracing::warn!(gitea = gitea.is_some(), redmine = redmine.is_some(), "missing system credentials; scope choices from those systems are empty");
        }
        Systems { http: reqwest::Client::builder().timeout(Duration::from_secs(20)).build().expect("HTTP client"), gitea, redmine }
    }

    async fn get(&self, url: String, headers: &[(&str, &str)]) -> Option<Value> {
        let mut req = self.http.get(url);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let r = req.send().await.ok()?;
        if !r.status().is_success() {
            return None;
        }
        r.json().await.ok()
    }

    async fn has_gitea_account(&self, email: &str) -> bool {
        let Some((base, token)) = &self.gitea else { return false };
        let auth = format!("token {token}");
        for page in 1..=100 {
            let Some(users) = self.get(format!("{base}/api/v1/admin/users?limit=50&page={page}"), &[("Authorization", &auth)]).await else { return false };
            let Some(list) = users.as_array().filter(|l| !l.is_empty()) else { return false };
            if list.iter().any(|u| u["email"].as_str().is_some_and(|e| e.eq_ignore_ascii_case(email))) {
                return true;
            }
        }
        false
    }

    async fn redmine_projects(&self, email: &str) -> Vec<(String, String)> {
        let Some((base, key)) = &self.redmine else { return Vec::new() };
        let users = self.get(format!("{base}/users.json?name={}&limit=5", urlencoding::encode(email)), &[("X-Redmine-API-Key", key)]).await;
        let Some(login) = users.and_then(|v| {
            v["users"].as_array()?.iter().find(|u| u["mail"].as_str().is_some_and(|m| m.eq_ignore_ascii_case(email)))?["login"].as_str().map(str::to_string)
        }) else {
            return Vec::new();
        };
        let Some(list) = self.get(format!("{base}/projects.json?limit=100"), &[("X-Redmine-API-Key", key), ("X-Redmine-Switch-User", &login)]).await else { return Vec::new() };
        let mut out: Vec<(String, String)> = list["projects"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|p| Some((p["identifier"].as_str()?.to_string(), p["name"].as_str()?.to_string())))
            .filter(|(id, _)| !offlimits::redmine_project(id))
            .collect();
        out.sort();
        out
    }

    /// Everything `user` can access, for one team's channels.
    pub async fn of(&self, mm: &Mattermost, user: &User, team_id: &str) -> Access {
        let (gitea, redmine_projects, channels) = tokio::join!(self.has_gitea_account(&user.email), self.redmine_projects(&user.email), mm.user_channels(&user.id, team_id));
        let channels = channels.unwrap_or_default().into_iter().filter(|(name, _)| !offlimits::mattermost_channel(name)).collect();
        Access { gitea, redmine_projects, channels }
    }
}
