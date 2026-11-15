//! Gitea: the platform's admin token.

use anyhow::{Context, Result};
use serde_json::{Value, json};
use super::{ADMIN_PASSWORD, basic};

const GITEA: &str = "http://localhost:3000";

pub(super) fn gitea() -> Result<String> {
    let name = format!("coworker-platform-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let token: Value = ureq::post(&format!("{GITEA}/api/v1/users/foo-admin/tokens"))
        .set("Authorization", &basic("foo-admin", ADMIN_PASSWORD))
        .send_json(json!({
            "name": name,
            "scopes": ["read:repository", "read:organization", "read:user", "read:issue", "read:admin"]
        }))
        .context("creating the Gitea token")?
        .into_json()?;
    token["sha1"].as_str().map(str::to_string).context("Gitea returned no token")
}
