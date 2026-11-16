//! `cargo xtask bootstrap`: creates the credentials the MCP servers use, one per system
//! (ADR 0001: each MCP server holds only its own system's key), and writes them to `.env`.
//! Idempotent: a credential already in `.env` is kept unless `--force`.
//!
//!   Mattermost  admin personal access token (turns on access tokens and bot accounts first)
//!   Gitea       admin API token (read scopes; used with `Sudo:` to act as the requester)
//!   Redmine     admin API key (used with `X-Redmine-Switch-User:`)
//!   BookStack   API token of a dedicated "Coworker reader" user, whose role sees every book
//!               except the restricted People Ops - Confidential one (no impersonation there)
//!
//! Uses the seed's documented admin logins (README.md). Local stack only.

mod bookstack;
mod gitea;
mod mattermost;
mod redmine;

use bookstack::{bookstack, eval_injection_page};
use gitea::gitea;
use mattermost::{BOTS, alerts_bot, allow_internal_hosts, bot_token_key, mattermost, mattermost_bot, slash_command};
use redmine::{KRAKI_REDMINE_PROJECTS, redmine, redmine_coworker_user};

use crate::{env_get, env_set, step};
use anyhow::{Context, Result, bail};
use std::process::Command;

/// The seed's documented admin password (README.md).
pub(crate) const ADMIN_PASSWORD: &str = "Foo-Admin-2026!";

/// The .env values that bootstrap makes, apart from the per-coworker bot tokens.
const CREDENTIALS: &[&str] = &[
    "MATTERMOST_TOKEN",
    "GITEA_TOKEN",
    "REDMINE_API_KEY",
    "BOOKSTACK_TOKEN_ID",
    "BOOKSTACK_TOKEN_SECRET",
    "SETUP_SLASH_TOKENS",
    "SETUP_STATE_KEY",
    "AUDIT_OWNER_PASSWORD",
    "AUDIT_WRITER_PASSWORD",
    "AUDIT_READER_PASSWORD",
    "AUDITOR_ADMINS",
    "ALERTS_BOT_TOKEN",
    "ALERTS_CHANNEL_ID",
    "WORKER_CLIENT_SECRET",
];

/// `cargo xtask bootstrap`: makes what is missing (everything with `--force`), then says to
/// restart the platform so it picks the values up.
pub fn bootstrap(force: bool) -> Result<()> {
    create_credentials(force)?;
    println!("\nCredentials are in .env (gitignored). Restart the platform to pick them up: cargo xtask up");
    Ok(())
}

/// Makes the credentials and the seed extras. Needs only the Foo stack running, so
/// `cargo xtask up` calls it on a first start before the platform starts.
pub(crate) fn create_credentials(force: bool) -> Result<()> {
    let need = |key: &str| force || env_get(key).is_none();
    system_credentials(&need)?;
    coworker_bots(&need)?;
    platform_secrets(&need)?;
    seed_extras()
}

/// Every credential bootstrap makes, the bot tokens included.
fn credential_keys() -> Vec<String> {
    let bots = BOTS.iter().map(|b| bot_token_key(b.coworker));
    CREDENTIALS.iter().map(|k| k.to_string()).chain(bots).collect()
}

/// The credentials not in .env yet: any at all means the platform can't start.
pub(crate) fn missing_credentials() -> Vec<String> {
    credential_keys().into_iter().filter(|k| env_get(k).is_none()).collect()
}

/// Forgets the credentials, after `down --volumes` deleted the accounts and databases they
/// belong to; the next `up` makes new ones.
pub(crate) fn forget_credentials() -> Result<()> {
    crate::settings::env_remove(&credential_keys())
}

/// Whether a .env value still has to be made (missing, or --force).
type Need<'a> = &'a dyn Fn(&str) -> bool;

/// The platform's admin credentials for the four systems.
pub(super) fn system_credentials(need: Need) -> Result<()> {
    if need("MATTERMOST_TOKEN") {
        step("Mattermost: enable access tokens and bot accounts, create the platform's admin token");
        env_set("MATTERMOST_TOKEN", &mattermost()?)?;
    }
    if need("GITEA_TOKEN") {
        step("Gitea: create the platform's admin token");
        env_set("GITEA_TOKEN", &gitea()?)?;
    }
    if need("REDMINE_API_KEY") {
        step("Redmine: read the admin API key");
        env_set("REDMINE_API_KEY", &redmine()?)?;
    }
    if need("BOOKSTACK_TOKEN_ID") || need("BOOKSTACK_TOKEN_SECRET") {
        step("BookStack: create the Coworker reader user, role and API token");
        let (id, secret) = bookstack()?;
        env_set("BOOKSTACK_TOKEN_ID", &id)?;
        env_set("BOOKSTACK_TOKEN_SECRET", &secret)?;
    }
    Ok(())
}

/// The coworkers' Mattermost bots, and /kraki with the key that signs its dialogs.
pub(super) fn coworker_bots(need: Need) -> Result<()> {
    for bot in BOTS {
        let key = bot_token_key(bot.coworker);
        if need(&key) {
            step(&format!("Mattermost: bot @{} for coworker {}, its token, team and channels (phase 3)", bot.username, bot.coworker));
            env_set(&key, &mattermost_bot(bot)?)?;
        }
    }
    if need("SETUP_SLASH_TOKENS") {
        step("Mattermost: register /kraki (coworker setup, phase 4) in every team, and let Mattermost call the setup service");
        env_set("SETUP_SLASH_TOKENS", &slash_command()?)?;
    }
    if need("SETUP_STATE_KEY") {
        step("Setup service: key that signs its dialogs and setup-card buttons");
        env_set("SETUP_STATE_KEY", &format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple()))?;
    }
    Ok(())
}

/// The audit log's roles, the alerts page and its bot, and the worker pool's Keycloak secret.
pub(super) fn platform_secrets(need: Need) -> Result<()> {
    for key in ["AUDIT_OWNER_PASSWORD", "AUDIT_WRITER_PASSWORD", "AUDIT_READER_PASSWORD"] {
        if need(key) {
            step(&format!("Audit log: password of the Postgres role behind {key} (ADR 0013)"));
            env_set(key, &uuid::Uuid::new_v4().simple().to_string())?;
        }
    }
    if need("AUDITOR_ADMINS") {
        step("Alerts page: account admin, with the seed's admin password, stored hashed (ADR 0014)");
        env_set("AUDITOR_ADMINS", &admin_account("admin", ADMIN_PASSWORD))?;
    }
    if need("ALERTS_BOT_TOKEN") || need("ALERTS_CHANNEL_ID") {
        step("Mattermost: private channel ~platform-alerts and the bot @kraki-alerts that posts the auditor's alerts (ADR 0013)");
        let (token, channel) = alerts_bot()?;
        env_set("ALERTS_BOT_TOKEN", &token)?;
        env_set("ALERTS_CHANNEL_ID", &channel)?;
    }
    if need("WORKER_CLIENT_SECRET") {
        step("Keycloak: secret of the worker pool's client coworker-worker (imported with the realm, ADR 0010)");
        env_set("WORKER_CLIENT_SECRET", &format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple()))?;
    }
    Ok(())
}

/// What the seed needs on top, every time: Kraki's Redmine user, Mattermost's internal hosts,
/// the eval-only wiki page.
pub(super) fn seed_extras() -> Result<()> {
    step("Redmine: user kraki for the coworker Kraki, a Reporter in its projects, so it can file approved tickets (phase 5, ADR 0001)");
    redmine_coworker_user("kraki", "Kraki", KRAKI_REDMINE_PROJECTS)?;
    step("Mattermost: allow it to call the platform on the internal network (setup's /kraki, the gateway's Approve / Reject)");
    allow_internal_hosts(&["setup", "gateway"])?;
    step("BookStack: add the eval-only page with hidden instructions (case P5, ADR 0008)");
    eval_injection_page()
}

pub(super) fn basic(user: &str, password: &str) -> String {
    use std::io::Write;
    let mut raw = Vec::new();
    write!(raw, "{user}:{password}").unwrap();
    format!("Basic {}", base64_encode(&raw))
}

pub(super) fn base64_encode(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// `<user>:<salt hex>:<argon2id hex>`, the format the auditor reads (no `$`, so .env stays literal).
pub(super) fn admin_account(user: &str, password: &str) -> String {
    let salt = *uuid::Uuid::new_v4().as_bytes();
    let mut hash = [0u8; 32];
    argon2::Argon2::default().hash_password_into(password.as_bytes(), &salt, &mut hash).expect("argon2");
    format!("{user}:{}:{}", hex::encode(salt), hex::encode(hash))
}

/// Runs a command in a Compose service and returns stdout.
pub(super) fn exec(service: &str, args: &[&str]) -> Result<String> {
    let out = Command::new("docker")
        .current_dir(crate::root())
        .env("MSYS_NO_PATHCONV", "1")
        .args(["compose", "-p", crate::PROJECT, "exec", "-T", service])
        .args(args)
        .output()
        .with_context(|| format!("docker compose exec {service}"))?;
    if !out.status.success() {
        bail!("{service}: {}", String::from_utf8_lossy(&out.stderr));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard_alphabet() {
        assert_eq!(base64_encode(b"pk-lf-local:sk-lf-local"), "cGstbGYtbG9jYWw6c2stbGYtbG9jYWw=");
        assert_eq!(base64_encode(b"ab"), "YWI=");
        assert_eq!(base64_encode(b"a"), "YQ==");
    }
}
