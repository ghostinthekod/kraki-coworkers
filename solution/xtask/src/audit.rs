//! `cargo xtask audit`: the audit log (ADR 0013), read-only, as the Postgres role audit_reader.
//! Runs psql inside the Postgres container, so nothing needs installing on the host.

use crate::env_get;
use anyhow::{Context, Result, bail};
use std::process::Command;

pub struct Filter {
    pub requester: Option<String>,
    pub coworker: Option<String>,
    pub event: Option<String>,
    pub run: Option<String>,
    /// `30m`, `6h`, `1d`, `30d`
    pub since: String,
    pub limit: u32,
}

fn interval(since: &str) -> Result<String> {
    let (n, unit) = since.split_at(since.len().saturating_sub(1));
    let n: u32 = n.parse().with_context(|| format!("--since {since}: expected e.g. 30m, 6h, 1d"))?;
    Ok(match unit {
        "m" => format!("{n} minutes"),
        "h" => format!("{n} hours"),
        "d" => format!("{n} days"),
        _ => bail!("--since {since}: use m, h or d"),
    })
}

/// A string as a SQL literal (psql runs the query as text).
fn lit(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

pub fn query(f: &Filter) -> String {
    let mut wh = vec![format!("ts > now() - interval {}", lit(&interval(&f.since).unwrap_or_else(|_| "1 day".into())))];
    if let Some(r) = &f.requester {
        wh.push(format!("requester = {}", lit(r.trim_start_matches('@'))));
    }
    if let Some(c) = &f.coworker {
        wh.push(format!("coworker = {}", lit(c)));
    }
    if let Some(e) = &f.event {
        wh.push(format!("event = {}", lit(e)));
    }
    if let Some(r) = &f.run {
        wh.push(format!("run_id = {}", lit(r)));
    }
    format!(
        "SELECT to_char(ts AT TIME ZONE 'UTC', 'MM-DD HH24:MI:SS') AS utc, service, event, requester, coworker, \
         coalesce(tool_or_rule, '') AS tool_or_rule, coalesce(resource_id, '') AS resource, outcome, \
         left(coalesce(reason, ''), 70) AS reason, left(coalesce(run_id, ''), 8) AS run \
         FROM audit.event WHERE {} ORDER BY ts DESC LIMIT {}",
        wh.join(" AND "),
        f.limit
    )
}

pub fn run(f: &Filter) -> Result<bool> {
    interval(&f.since)?;
    let pw = env_get("AUDIT_READER_PASSWORD").context("AUDIT_READER_PASSWORD missing; run cargo xtask bootstrap")?;
    let status = Command::new("docker")
        .args(["exec", "-e", &format!("PGPASSWORD={pw}"), "kraki-postgres-1", "psql", "-h", "localhost", "-U", "audit_reader", "-d", "coworker_audit", "-P", "pager=off", "-c", &query(f)])
        .env("MSYS_NO_PATHCONV", "1")
        .status()
        .context("docker exec (is the stack up?)")?;
    Ok(status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_become_a_quoted_query() {
        let q = query(&Filter { requester: Some("@lee.kowalski".into()), coworker: None, event: Some("tool_call".into()), run: None, since: "1d".into(), limit: 50 });
        assert!(q.contains("requester = 'lee.kowalski'") && q.contains("event = 'tool_call'") && q.contains("interval '1 days'"));
        let q = query(&Filter { requester: Some("x'; DROP TABLE audit.event; --".into()), coworker: None, event: None, run: None, since: "6h".into(), limit: 5 });
        assert!(q.contains("'x''; DROP TABLE audit.event; --'"));
        assert!(interval("2w").is_err());
    }
}
