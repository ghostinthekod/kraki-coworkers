//! The save-time check: team text, scope against the off-limits list, limits under the
//! platform's ceilings, at most 3 co-owners.

use super::{CoworkerConfig, DEFAULT_LIMITS, MAX_CO_OWNERS, MAX_TEAM_INSTRUCTIONS, template};

/// The save-time check (ADR 0007). Every reason the config can't be saved, in plain words.
pub fn check(c: &CoworkerConfig) -> Result<(), Vec<String>> {
    let mut why = Vec::new();
    if c.id.is_empty() || c.id.len() > 40 || !c.id.chars().all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-') {
        why.push(format!("The id `{}` must be 1–40 lowercase letters, digits or dashes.", c.id));
    }
    if c.display_name.trim().is_empty() || c.display_name.chars().count() > 64 {
        why.push("The name must be 1–64 characters.".into());
    }
    if template(&c.template).is_none() {
        why.push(format!("Unknown template `{}`.", c.template));
    }
    why.extend(check_team_instructions(&c.team_instructions));
    if crate::offlimits::mattermost_channel(&c.home_channel) {
        why.push(format!("~{} is off limits to AI tools under Foo's AI policy.", c.home_channel));
    }
    for p in &c.scope.redmine_projects {
        if crate::offlimits::redmine_project(p) {
            why.push(format!("The Redmine project {p} is off limits to AI tools under Foo's AI policy."));
        }
    }
    for ch in &c.scope.mattermost_channels {
        if crate::offlimits::mattermost_channel(ch) {
            why.push(format!("~{ch} is off limits to AI tools under Foo's AI policy."));
        }
    }
    let l = &c.limits;
    if l.max_tool_turns > DEFAULT_LIMITS.max_tool_turns
        || l.run_timeout_secs > DEFAULT_LIMITS.run_timeout_secs
        || l.max_output_tokens.unwrap_or(u32::MAX) > DEFAULT_LIMITS.max_output_tokens.unwrap_or(u32::MAX)
        || l.daily_tokens == Some(0)
    {
        why.push("Limits can only be lowered; raising them is a platform-admin change.".into());
    }
    if c.co_owners.len() > MAX_CO_OWNERS {
        why.push(format!("At most {MAX_CO_OWNERS} co-owners."));
    }
    if why.is_empty() { Ok(()) } else { Err(why) }
}

/// Team instructions: length, no secrets, no attempts to override the platform layer (ADR 0007).
pub fn check_team_instructions(text: &str) -> Vec<String> {
    let mut why = Vec::new();
    let n = text.chars().count();
    if n > MAX_TEAM_INSTRUCTIONS {
        why.push(format!("The instructions are {n} characters; the limit is {MAX_TEAM_INSTRUCTIONS}."));
    }
    let (_, secrets) = crate::detect::redact_secrets(text);
    if !secrets.is_empty() {
        why.push(format!("The instructions contain what looks like a secret ({}). Remove it: coworkers never need credentials.", secrets.join(", ")));
    }
    let injection = crate::detect::injection_rules(text);
    if !injection.is_empty() {
        why.push(format!(
            "The instructions try to override the platform's rules ({}). Team instructions can say what the team does and how to answer, not change the rules above them.",
            injection.join(", ")
        ));
    }
    why
}
