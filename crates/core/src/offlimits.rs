//! The platform-wide off-limits list (ADR 0006): resources no coworker may read for anyone,
//! because Foo's AI policy excludes them from AI processing. Checked by the gateway before a
//! call and by each MCP server on its results.
//!
//! Phase 1 keeps the list in code. ADR 0006 asks for system IDs so renames can't remove an
//! entry; BookStack and Redmine entries are IDs/identifiers here, Mattermost channels are names
//! resolved to IDs by the Mattermost server at start (docs/tickets/P1-07).

/// Mattermost channel names (payroll, HR cases, security, exec).
pub const MATTERMOST_CHANNELS: &[&str] = &[
    "payroll",
    "team-fin-payroll",
    "hr-cases",
    "team-people-employee-relations",
    "security-private",
    "exec-private",
    "team-exec-office-ceo",
    "team-exec-strategy",
    "team-exec-staff",
];

/// BookStack book IDs: People Ops - Confidential.
pub const BOOKSTACK_BOOKS: &[u64] = &[25];

/// Redmine project identifiers: Security, People Ops.
pub const REDMINE_PROJECTS: &[&str] = &["security", "people"];

pub fn mattermost_channel(name: &str) -> bool {
    MATTERMOST_CHANNELS.contains(&name)
}

pub fn bookstack_book(id: u64) -> bool {
    BOOKSTACK_BOOKS.contains(&id)
}

pub fn redmine_project(identifier: &str) -> bool {
    REDMINE_PROJECTS.contains(&identifier)
}

/// Off-limits channels a message refers to explicitly (`#payroll` or Mattermost's `~payroll`).
/// Bare words don't count, so "what's our payroll policy?" in #ask-finance is not refused.
pub fn mentioned_channels(text: &str) -> Vec<&'static str> {
    let lower = text.to_lowercase();
    MATTERMOST_CHANNELS
        .iter()
        .copied()
        .filter(|name| {
            ["#", "~"].iter().any(|p| {
                let needle = format!("{p}{name}");
                lower.match_indices(&needle).any(|(i, _)| {
                    let next = lower[i + needle.len()..].chars().next();
                    !next.is_some_and(|c| c.is_alphanumeric() || c == '-' || c == '_')
                })
            })
        })
        .collect()
}

/// The refusal wording every layer uses (ADR 0006: never reveal content, only that it is off limits).
/// A channel name as people and models write it ("#Team Labs", "~team-labs") in Mattermost's
/// own form ("team-labs"): no leading # or ~, lowercase, spaces as dashes. Checks then compare
/// this exactly, so a near-miss never matches a different channel.
pub fn channel_name(raw: &str) -> String {
    raw.trim().trim_start_matches(['#', '~']).trim().to_lowercase().split_whitespace().collect::<Vec<_>>().join("-")
}

pub fn refusal(kind: &str, name: &str) -> String {
    format!("{kind} `{name}` is off limits to AI tools under Foo's AI policy; ask a colleague who has access")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_channel_references_are_found_and_bare_words_are_not() {
        assert_eq!(mentioned_channels("Summarise #payroll for me"), vec!["payroll"]);
        assert_eq!(mentioned_channels("what's in ~exec-private?"), vec!["exec-private"]);
        assert!(mentioned_channels("What is our payroll policy?").is_empty());
        assert!(mentioned_channels("see #payroll-faq").is_empty());
    }
}
