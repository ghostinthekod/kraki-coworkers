//! Redmine: the admin API key, and Kraki's own user for approved tickets.

use crate::env_get;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use super::{ADMIN_PASSWORD, basic};

const REDMINE: &str = "http://localhost:3080";

/// Kraki's Redmine projects: keep in step with its scope in crates/core/src/config/seeds.rs.
pub(super) const KRAKI_REDMINE_PROJECTS: &[&str] = &["eng", "it", "legal"];

/// A Redmine user for a coworker (ADR 0001: writes as the coworker's own limited user), with the
/// Reporter role (may add issues) in its projects only. Idempotent.
pub(super) fn redmine_coworker_user(login: &str, name: &str, projects: &[&str]) -> Result<()> {
    let key = env_get("REDMINE_API_KEY").context("REDMINE_API_KEY missing; run the Redmine step first")?;
    let found: Value = ureq::get(&format!("{REDMINE}/users.json?name={login}")).set("X-Redmine-API-Key", &key).call()?.into_json()?;
    let existing = found["users"].as_array().and_then(|u| u.iter().find(|u| u["login"] == login).cloned());
    let user_id = match existing {
        Some(u) => u["id"].as_u64().unwrap_or_default(),
        None => {
            let made: Value = ureq::post(&format!("{REDMINE}/users.json"))
                .set("X-Redmine-API-Key", &key)
                .send_json(json!({ "user": {
                    "login": login, "firstname": name, "lastname": "(AI coworker)",
                    "mail": format!("{login}@coworkers.foo.example"),
                    // Nobody signs in as it: the platform acts as it with the admin key (Switch-User).
                    "password": format!("{}{}", uuid::Uuid::new_v4().simple(), "Aa1!"),
                    "mail_notification": "none"
                } }))
                .context("creating the coworker's Redmine user")?
                .into_json()?;
            made["user"]["id"].as_u64().unwrap_or_default()
        }
    };
    if user_id == 0 {
        bail!("couldn't create or find the Redmine user {login}");
    }
    let roles: Value = ureq::get(&format!("{REDMINE}/roles.json")).set("X-Redmine-API-Key", &key).call()?.into_json()?;
    let reporter = roles["roles"].as_array().and_then(|r| r.iter().find(|r| r["name"] == "Reporter")).and_then(|r| r["id"].as_u64()).context("Redmine has no Reporter role")?;
    for p in projects {
        // 422 when it is already a member: fine.
        let _ = ureq::post(&format!("{REDMINE}/projects/{p}/memberships.json"))
            .set("X-Redmine-API-Key", &key)
            .send_json(json!({ "membership": { "user_id": user_id, "role_ids": [reporter] } }));
        println!("  {login} is a Reporter in {p}");
    }
    Ok(())
}

pub(super) fn redmine() -> Result<String> {
    let me: Value = ureq::get(&format!("{REDMINE}/users/current.json"))
        .set("Authorization", &basic("admin", ADMIN_PASSWORD))
        .call()
        .context("reading the Redmine admin account")?
        .into_json()?;
    me["user"]["api_key"].as_str().map(str::to_string).context("Redmine returned no api_key (is the REST API enabled?)")
}
