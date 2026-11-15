//! G3 (ADR 0006 layer 4, ADR 0001 scope): the checks on a tool call before it leaves the gateway,
//! and on its result after. Pure, so it is unit-tested.

use coworker_core::dates::age_days;
use coworker_core::mcp::{ToolDef, ToolResult};
use coworker_core::offlimits;
use coworker_core::source::{OFF_LIMITS, PRIVATE};
use coworker_core::token::RunClaims;
use serde_json::{Value, json};

/// G3 checks on the arguments, before the call leaves the gateway (ADR 0006 layer 4, ADR 0001 scope).
pub fn check_call(claims: &RunClaims, tool: &str, args: &Value) -> Option<ToolResult> {
    if !claims.scope.tools().contains(&tool) {
        return Some(ToolResult::rejected(format!("`{tool}` is not available to this coworker")));
    }
    if let Some(raw) = args.get("channel").and_then(Value::as_str) {
        let ch = offlimits::channel_name(raw);
        if offlimits::mattermost_channel(&ch) {
            return Some(ToolResult::rejected(offlimits::refusal("The channel", &format!("#{ch}"))));
        }
        if !claims.scope.mattermost_channels.contains(&ch) {
            // Name the channels it may read, so the model can retry with the exact name.
            let allowed: Vec<String> = claims.scope.mattermost_channels.iter().map(|c| format!("#{c}")).collect();
            return Some(ToolResult::rejected(format!("#{ch} is not one of this coworker's channels; it may read {}", allowed.join(", "))));
        }
    }
    if let Some(p) = args.get("project").and_then(Value::as_str) {
        if offlimits::redmine_project(p) {
            return Some(ToolResult::rejected(offlimits::refusal("The Redmine project", p)));
        }
        if !claims.scope.redmine_projects.iter().any(|x| x == p) {
            return Some(ToolResult::rejected(format!("project `{p}` is outside this coworker's scope")));
        }
    }
    None
}

/// A tool as this run may use it: `read_channel` takes only the exact names of the coworker's
/// channels, so the model picks one instead of guessing the spelling from the question.
pub fn narrow(mut t: ToolDef, claims: &RunClaims) -> ToolDef {
    if t.name == "read_channel" && !claims.scope.mattermost_channels.is_empty() {
        let names = &claims.scope.mattermost_channels;
        t.input_schema["properties"]["channel"]["enum"] = json!(names);
        t.input_schema["properties"]["channel"]["description"] = json!(format!("The channel's exact name; one of: {}", names.join(", ")));
    }
    t
}

/// The model's arguments in the systems' own form: a channel written "#Team Labs" becomes
/// "team-labs" before any check or call.
pub fn tidy_args(mut args: Value) -> Value {
    if let Some(ch) = args.get("channel").and_then(Value::as_str) {
        args["channel"] = json!(offlimits::channel_name(ch));
    }
    args
}

/// After the call: mark stale sources, and apply the audience rule (ADR 0001): private content
/// may only go to the requester alone (DM) or to one of the coworker's own channels. In any other
/// channel it would reach people who may not have access, so the result is withheld.
pub fn post_process(claims: &RunClaims, mut result: ToolResult) -> ToolResult {
    let threshold = claims.freshness_threshold_days as i64;
    for s in &mut result.sources {
        if let Some(days) = s.updated_at.as_deref().and_then(age_days) {
            s.stale = days > threshold;
        }
    }
    if result.sources.iter().any(|s| s.restriction == OFF_LIMITS) {
        // Defense in depth: a server should never return these; if one does, nothing leaves.
        return ToolResult::rejected("withheld: the result contained off-limits content");
    }
    let audience_ok = match claims.audience.kind.as_str() {
        "dm" | "none" => true,
        _ => claims.audience.channel.as_ref().is_some_and(|c| claims.scope.mattermost_channels.contains(c)),
    };
    if !audience_ok && result.sources.iter().any(|s| s.restriction == PRIVATE) {
        return ToolResult::rejected(format!(
            "withheld: the result contains private content and the reply goes to #{}, outside this coworker's channels",
            claims.audience.channel.as_deref().unwrap_or("?")
        ));
    }
    result
}


#[cfg(test)]
mod tests {
    use super::*;
    use coworker_core::config::Scope;
    use coworker_core::mcp::Outcome;
    use coworker_core::source::Source;
    use coworker_core::token::Audience;

    fn claims(channel: &str) -> RunClaims {
        RunClaims {
            sub: Some("lee.kowalski".into()),
            email: Some("lee.kowalski@foo.example".into()),
            act: "eng-api-gateway".into(),
            config_version: 2,
            scope: Scope { gitea: true, bookstack: true, redmine_projects: vec!["eng".into()], mattermost_channels: vec!["eng-all".into()], propose_tickets: false },
            audience: Audience { kind: "channel".into(), channel: Some(channel.into()), channel_type: Some("O".into()) },
            home_channel: "team-eng-api-gateway".into(),
            freshness_threshold_days: 365,
            run_id: "r".into(),
            iat: 0,
            exp: u64::MAX,
        }
    }

    fn src(restriction: &str, updated: &str) -> Source {
        Source { id: "x".into(), system: "redmine".into(), url: "u".into(), title: "t".into(), updated_at: Some(updated.into()), restriction: restriction.into(), stale: false }
    }

    #[test]
    fn off_limits_and_out_of_scope_arguments_are_refused_before_the_call() {
        let c = claims("eng-all");
        assert!(check_call(&c, "read_channel", &json!({ "channel": "#payroll" })).is_some());
        assert!(check_call(&c, "read_channel", &json!({ "channel": "random" })).is_some());
        assert!(check_call(&c, "query_tickets", &json!({ "project": "security" })).is_some());
        assert!(check_call(&c, "query_tickets", &json!({ "project": "finance" })).is_some());
        assert!(check_call(&c, "read_channel", &json!({ "channel": "eng-all" })).is_none());
        assert!(check_call(&c, "who_owns", &json!({ "service": "billing" })).is_none());
    }

    #[test]
    fn channel_names_are_tidied_and_refusals_name_the_allowed_channels() {
        assert_eq!(tidy_args(json!({ "channel": "#Eng All", "limit": 1 })), json!({ "channel": "eng-all", "limit": 1 }));
        assert_eq!(offlimits::channel_name("~team-labs-prototyping"), "team-labs-prototyping");
        let c = claims("eng-all");
        assert!(check_call(&c, "read_channel", &tidy_args(json!({ "channel": "#Eng All" }))).is_none());
        let refused = check_call(&c, "read_channel", &json!({ "channel": "teams-labs" })).unwrap();
        assert!(matches!(&refused.outcome, Outcome::Rejected(r) if r.contains("it may read #eng-all")));
        // Off limits stays off limits whatever the spelling.
        assert!(matches!(check_call(&c, "read_channel", &tidy_args(json!({ "channel": "#Payroll" }))).unwrap().outcome, Outcome::Rejected(r) if r.contains("off limits")));
    }

    #[test]
    fn tools_outside_scope_are_refused() {
        let mut c = claims("eng-all");
        c.scope.gitea = false;
        assert!(check_call(&c, "who_owns", &json!({ "service": "billing" })).is_some());
    }

    #[test]
    fn old_sources_are_marked_stale() {
        let r = post_process(&claims("eng-all"), ToolResult::ok(json!({}), vec![src("public", "2024-08-19"), src("public", "2099-01-01")]));
        assert!(r.sources[0].stale);
        assert!(!r.sources[1].stale);
    }

    #[test]
    fn private_content_is_withheld_from_channels_outside_scope() {
        let private = || ToolResult::ok(json!({}), vec![src(PRIVATE, "2026-09-01")]);
        assert_eq!(post_process(&claims("eng-all"), private()).kind(), "ok");
        assert_eq!(post_process(&claims("random"), private()).kind(), "rejected");
        let mut dm = claims("x");
        dm.audience = Audience { kind: "dm".into(), channel: None, channel_type: Some("D".into()) };
        assert_eq!(post_process(&dm, private()).kind(), "ok");
    }

    #[test]
    fn off_limits_sources_never_leave() {
        let r = post_process(&claims("eng-all"), ToolResult::ok(json!({}), vec![src(coworker_core::source::OFF_LIMITS, "2026-09-01")]));
        assert_eq!(r.kind(), "rejected");
    }
}
