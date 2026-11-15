//! The MCP server's settings: the only place in this crate that reads environment variables
//! (the run token key reads its own in `coworker_core`).

use coworker_core::env::{Platform, required, url, var};
use crate::{bookstack, gitea, mattermost, redmine};

pub struct Settings {
    pub listen_addr: String,
    /// Logs and traces.
    pub platform: Platform,
    /// RUN_TOKEN_KEY, shared with the gateway.
    pub run_token_key: Option<String>,
    pub system: SystemSettings,
}

/// The one system this process serves (`SYSTEM`), with its credentials.
pub enum SystemSettings {
    Gitea(gitea::Config),
    Redmine(redmine::Config),
    BookStack(bookstack::Config),
    Mattermost(mattermost::Config),
}

impl Settings {
    pub fn from_env() -> anyhow::Result<Self> {
        let system = match var("SYSTEM").unwrap_or_default().as_str() {
            "gitea" => SystemSettings::Gitea(gitea::Config { url: url("GITEA_URL", "http://gitea:3000"), public_url: url("GITEA_PUBLIC_URL", "http://localhost:3000"), token: required("GITEA_TOKEN")? }),
            "redmine" => SystemSettings::Redmine(redmine::Config { url: url("REDMINE_URL", "http://redmine:3000"), public_url: url("REDMINE_PUBLIC_URL", "http://localhost:3080"), api_key: required("REDMINE_API_KEY")? }),
            "bookstack" => SystemSettings::BookStack(bookstack::Config {
                url: url("BOOKSTACK_URL", "http://wiki"),
                public_url: url("BOOKSTACK_PUBLIC_URL", "http://localhost:6875"),
                token_id: required("BOOKSTACK_TOKEN_ID")?,
                token_secret: required("BOOKSTACK_TOKEN_SECRET")?,
            }),
            "mattermost" => SystemSettings::Mattermost(mattermost::Config {
                url: url("MATTERMOST_URL", "http://mattermost:8065"),
                public_url: url("MATTERMOST_PUBLIC_URL", "http://localhost:8065"),
                token: required("MATTERMOST_TOKEN")?,
            }),
            other => anyhow::bail!("SYSTEM must be gitea, redmine, bookstack or mattermost (got `{other}`)"),
        };
        Ok(Settings {
            listen_addr: var("LISTEN_ADDR").unwrap_or_else(|| "0.0.0.0:8080".into()),
            platform: Platform::read(&format!("coworker-mcp-{}", system.name()))?,
            run_token_key: var("RUN_TOKEN_KEY"),
            system,
        })
    }
}

impl SystemSettings {
    pub fn name(&self) -> &'static str {
        match self {
            SystemSettings::Gitea(_) => "gitea",
            SystemSettings::Redmine(_) => "redmine",
            SystemSettings::BookStack(_) => "bookstack",
            SystemSettings::Mattermost(_) => "mattermost",
        }
    }
}
