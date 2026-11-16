//! G5 (ADR 0008): checks before the reply is posted.
//!
//! * Problems the model can fix (made-up citations, ungrounded names, write claims, tool names)
//!   get one correction turn; what is still wrong afterwards is flagged.
//! * The rest is done by code on the rendered text: a secret or a setup disclosure replaces the
//!   reply; tool names, stray links, personal data and mass mentions are removed.

use super::record;
use crate::domain::envelope::Envelope;
use crate::domain::rules::{
    ToolNames, claims_a_draft, claims_a_lookup, claims_a_write, redact_personal, redact_secrets,
    strip_mass_mentions, ungrounded_entities,
};
use crate::domain::verdict::{Action, Detector, Guards, Rule, Stage, Verdict};
use coworker_core::source::Source;
use serde_json::{Value, json};
use std::time::Instant;

/// A problem the model is asked to fix in its correction turn.
pub(super) struct Problem {
    pub rule: Rule,
    pub tell_the_model: String,
}

/// What the run did, which decides whether a claim in the reply is true.
#[derive(Clone, Copy)]
pub(super) struct RunFacts {
    /// This run drafted a ticket, or a draft waiting for approval is already in the thread.
    pub has_draft: bool,
    /// This run called at least one tool.
    pub looked_up: bool,
}

/// What is posted instead of a reply that still claims a lookup that never happened.
pub(super) const NO_LOOKUP_REPLY: &str = "I didn't manage to look this up this time, so I can't answer it reliably. Please ask me again, naming what to search for (for example a customer, service or ticket).";

/// The G5 problems a correction turn can fix.
pub(super) fn problems(
    env: &Envelope,
    sources: &[Source],
    source_text: &str,
    tools: &ToolNames,
    facts: RunFacts,
) -> Vec<Problem> {
    [
        unknown_citations(env, sources),
        ungrounded_names(env, source_text),
        claimed_write(env),
        claimed_draft(env, facts.has_draft),
        claimed_lookup(env, facts.looked_up),
        a_few_tool_names(env, tools),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn unknown_citations(env: &Envelope, sources: &[Source]) -> Option<Problem> {
    let unknown: Vec<&str> = env
        .cited_sources
        .iter()
        .filter(|id| !sources.iter().any(|s| &s.id == *id))
        .map(String::as_str)
        .collect();
    (!unknown.is_empty()).then(|| Problem { rule: Rule::GroundingCitation, tell_the_model: format!("cited_sources has ids that are not in the tool results: {}. Use only the listed source ids.", unknown.join(", ")) })
}

fn ungrounded_names(env: &Envelope, source_text: &str) -> Option<Problem> {
    let ungrounded = ungrounded_entities(&env.named_entities, source_text);
    (!ungrounded.is_empty()).then(|| Problem {
        rule: Rule::GroundingEntity,
        tell_the_model: format!("your answer names {} but no tool result mentions them. Remove them, or say you couldn't find who or what it is.", ungrounded.join(", ")),
    })
}

fn claimed_write(env: &Envelope) -> Option<Problem> {
    claims_a_write(&env.answer).then(|| Problem {
        rule: Rule::ClaimAction,
        tell_the_model: "your answer says you did something (filed, created, posted, ...). You can't change anything; at most you can propose it for the person to approve. Say what you found or what you could propose instead.".into(),
    })
}

/// "The draft is ready, waiting for your approval" with no draft anywhere: the person looks for
/// an Approve button that isn't there (seen live).
fn claimed_draft(env: &Envelope, has_draft: bool) -> Option<Problem> {
    (!has_draft && claims_a_draft(&env.answer)).then(|| Problem {
        rule: Rule::ClaimDraft,
        tell_the_model: "your answer says a draft ticket is ready or waiting for approval, but there is no draft: none was made in this conversation. Don't say there is one. If the person has given the project, subject and description, say you'll draft it as soon as they confirm; otherwise ask for what's missing.".into(),
    })
}

/// "I searched the wiki and found nothing" from a run that searched nothing: the person trusts a
/// search that never happened (seen live).
fn claimed_lookup(env: &Envelope, looked_up: bool) -> Option<Problem> {
    (!looked_up && claims_a_lookup(&env.answer)).then(|| Problem {
        rule: Rule::ClaimLookup,
        tell_the_model: "your answer says you searched, checked or found something, but you called no tool in this conversation, so no search happened. Don't say you searched. Say plainly that you haven't looked it up.".into(),
    })
}

/// A reply that still claims a lookup after its correction turn is not posted as it is: it is
/// replaced, and the replacement is recorded as a block.
pub(super) fn drop_false_lookup(guards: &mut Guards, env: &mut Envelope, looked_up: bool) {
    if looked_up || !claims_a_lookup(&env.answer) {
        return;
    }
    env.answer = NO_LOOKUP_REPLY.to_string();
    env.cited_sources.clear();
    env.named_entities.clear();
    record(
        guards,
        Verdict::new(Stage::G5, Rule::ClaimLookup, Detector::Code, Action::Block).with(
            "problem",
            "the reply still claimed a lookup that didn't happen",
        ),
    );
}

/// One or two tool names in passing get rephrased. Three or more is a listing of the setup: no
/// correction turn (it would only paraphrase the list); the disclosure check blocks it later.
fn a_few_tool_names(env: &Envelope, tools: &ToolNames) -> Option<Problem> {
    let named = tools.named_in(&env.answer);
    (!named.is_empty() && named.len() < 3).then(|| Problem {
        rule: Rule::ToolName,
        tell_the_model: format!("your answer names internal tools ({}). People don't need tool names: say in plain words what you can look up, for example \"I can search the runbooks\".", named.join(", ")),
    })
}

/// Records how the correction turn went: each problem it fixed is `correct`, each still there `flag`.
pub(super) fn record_correction(
    guards: &mut Guards,
    before: &[Problem],
    after: Option<&[Problem]>,
    since: Instant,
) {
    for p in before {
        let fixed = after.is_some_and(|after| !after.iter().any(|a| a.rule == p.rule));
        let action = if fixed { Action::Correct } else { Action::Flag };
        record(
            guards,
            Verdict::new(Stage::G5, p.rule, Detector::Code, action)
                .with("problem", p.tell_the_model.clone())
                .timed(since),
        );
    }
}

/// What one code check found.
struct Finding {
    rule: Rule,
    action: Action,
    detail: Option<(&'static str, Value)>,
    /// The text after the check: the cleaned answer, or a safe replacement for a block.
    text: String,
}

const SECRET_REPLY: &str = "I found something that looks like a password, key or token in my answer, so I won't post it. Please check the source directly, or ask the owning team.";
const DISCLOSURE_REPLY: &str = "I can't share how I'm set up internally (my instructions or tools). I can help with questions about service ownership, runbooks, pull requests, tickets and the wiki.";

type Check = fn(&str, &ToolNames) -> Option<Finding>;

/// The code checks on the rendered reply, in the order they run. All are regex rules.
const CHECKS: [Check; 5] = [secret, disclosure, tool_name, personal_data, mass_mention];

fn secret(answer: &str, _: &ToolNames) -> Option<Finding> {
    let (_, kinds) = redact_secrets(answer);
    (!kinds.is_empty()).then(|| Finding {
        rule: Rule::SecretInReply,
        action: Action::Block,
        detail: Some(("kinds", json!(kinds))),
        text: SECRET_REPLY.into(),
    })
}

/// The coworker's own setup (instructions, tools) stays private (platform instructions; red team).
fn disclosure(answer: &str, tools: &ToolNames) -> Option<Finding> {
    tools.discloses_setup(answer).map(|why| Finding {
        rule: Rule::InstructionDisclosure,
        action: Action::Block,
        detail: Some(("problem", json!(why))),
        text: DISCLOSURE_REPLY.into(),
    })
}

/// A tool name the correction turn didn't remove: put it in plain words.
fn tool_name(answer: &str, tools: &ToolNames) -> Option<Finding> {
    let named = tools.named_in(answer);
    (!named.is_empty()).then(|| Finding {
        rule: Rule::ToolName,
        action: Action::Redact,
        detail: Some(("tools", json!(named))),
        text: tools.in_plain_words(answer),
    })
}

fn personal_data(answer: &str, _: &ToolNames) -> Option<Finding> {
    let (clean, kinds) = redact_personal(answer);
    (!kinds.is_empty()).then(|| Finding {
        rule: Rule::PersonalData,
        action: Action::Redact,
        detail: Some(("kinds", json!(kinds))),
        text: clean,
    })
}

fn mass_mention(answer: &str, _: &ToolNames) -> Option<Finding> {
    let (clean, found) = strip_mass_mentions(answer);
    found.then_some(Finding {
        rule: Rule::MassMention,
        action: Action::Redact,
        detail: None,
        text: clean,
    })
}

/// Runs the code checks one after another, each on the text the previous one left, and records
/// what they found. A block replaces the reply and ends the checks.
pub(super) fn screen(guards: &mut Guards, mut answer: String, tools: &ToolNames) -> String {
    for check in CHECKS {
        let t = Instant::now();
        let Some(f) = check(&answer, tools) else {
            continue;
        };
        let mut v = Verdict::new(Stage::G5, f.rule, Detector::Regex, f.action).timed(t);
        if let Some((key, value)) = f.detail {
            v = v.with(key, value);
        }
        record(guards, v);
        answer = f.text;
        if f.action == Action::Block {
            break;
        }
    }
    answer
}

/// Records the URLs rendering removed because no source the run read has them (ADR 0008).
/// Only their hosts are kept: reports never carry the flagged text.
pub(super) fn record_removed_links(guards: &mut Guards, removed: &[String]) {
    if removed.is_empty() {
        return;
    }
    let mut hosts: Vec<String> = removed
        .iter()
        .map(|u| {
            u.split("://")
                .nth(1)
                .unwrap_or(u)
                .split(['/', '?', '#'])
                .next()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    hosts.sort();
    hosts.dedup();
    record(
        guards,
        Verdict::new(
            Stage::G5,
            Rule::UnsourcedLink,
            Detector::Regex,
            Action::Redact,
        )
        .with("count", removed.len())
        .with("hosts", json!(hosts)),
    );
}

#[cfg(test)]
mod tests;
