//! Where xtask's settings come from: the process environment and the repo's `.env` file (the
//! one docker compose reads). The only place xtask reads either.

use crate::{DEFAULT_MODEL, root};
use anyhow::Result;

/// A value from `.env`, if set and non-empty.
pub(crate) fn env_get(key: &str) -> Option<String> {
    std::fs::read_to_string(root().join(".env"))
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")).map(|v| v.trim().to_string()))
        .filter(|v| !v.is_empty())
}

/// Sets `key=value` in `.env`, replacing an existing line or appending one.
pub(crate) fn env_set(key: &str, value: &str) -> Result<()> {
    let path = root().join(".env");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let prefix = format!("{key}=");
    let mut found = false;
    let mut lines: Vec<String> = text
        .lines()
        .map(|l| {
            if l.starts_with(&prefix) {
                found = true;
                format!("{key}={value}")
            } else {
                l.to_string()
            }
        })
        .collect();
    if !found {
        lines.push(format!("{key}={value}"));
    }
    std::fs::write(&path, lines.join("\n") + "\n")?;
    Ok(())
}

/// Removes the lines of these keys from `.env`, if it exists.
pub(crate) fn env_remove(keys: &[String]) -> Result<()> {
    let path = root().join(".env");
    let Ok(text) = std::fs::read_to_string(&path) else { return Ok(()) };
    let kept: Vec<&str> = text.lines().filter(|l| !keys.iter().any(|k| l.starts_with(&format!("{k}=")))).collect();
    std::fs::write(&path, kept.join("\n") + "\n")?;
    Ok(())
}

/// The coworker model: LLM_MODEL from the environment or .env, else the default.
pub(crate) fn model() -> String {
    var("LLM_MODEL").unwrap_or_else(|| {
        std::fs::read_to_string(root().join(".env"))
            .ok()
            .and_then(|t| t.lines().find_map(|l| l.strip_prefix("LLM_MODEL=").map(|v| v.trim().to_string())))
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| DEFAULT_MODEL.into())
    })
}


/// The injection classifier's threshold: the environment, `.env`, else the agent's default.
pub(crate) fn injection_threshold() -> String {
    var("INJECTION_THRESHOLD").or_else(|| env_get("INJECTION_THRESHOLD")).unwrap_or_else(|| "0.995 (default)".into())
}

/// Who started the run, and on which machine (for the run's metadata).
pub(crate) fn ran_by() -> (Option<String>, Option<String>) {
    (var("USERNAME").or_else(|| var("USER")), var("COMPUTERNAME").or_else(|| var("HOSTNAME")))
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}
