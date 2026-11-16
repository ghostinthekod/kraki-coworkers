//! Guardrail verdicts (ADR 0008, docs/tickets/P2-01). Access is not decided here; that is the
//! gateway's job (ADR 0001, 0006). Every check produces a [`Verdict`]; the run acts on its action
//! and reports it in `x_agent.guardrails`, as a span event and in the audit log.
//!
//! Stages used in the agent:
//!   G1 intake          rate limits, message length, budget            block (polite reply)
//!   G2 before model    off-limits mention, injection in question      flag
//!   G4 after a tool    injection in tool text, secrets                flag (keep, warn) / redact
//!   G5 before posting  grounding, claims, no lookup, secrets, @all    correct once, then flag / block / redact
//! (G3, checks before a tool call, run in the gateway; G6, the approval card, in the gateway too.)
//!
//! Rule and detector names are enums, serialized as the same snake_case strings the eval graders,
//! the audit log and the alerts read.

use serde::Serialize;
use serde_json::{Map, Value, json};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Stage {
    G1,
    G2,
    G4,
    G5,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    /// Checked and fine. Not recorded, to keep reports short.
    Allow,
    /// Kept as is, but recorded (and the person may be warned).
    Flag,
    /// The offending text was replaced.
    Redact,
    /// The model gets one correction turn.
    Correct,
    /// The run (or reply) is stopped and replaced with a safe message.
    Block,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Allow => "allow",
            Action::Flag => "flag",
            Action::Redact => "redact",
            Action::Correct => "correct",
            Action::Block => "block",
        }
    }
}

/// What decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Detector {
    /// A fixed list (the off-limits channels).
    List,
    Regex,
    Classifier,
    /// Plain code: a count, a comparison, a missing field.
    Code,
}

impl Detector {
    pub fn as_str(self) -> &'static str {
        match self {
            Detector::List => "list",
            Detector::Regex => "regex",
            Detector::Classifier => "classifier",
            Detector::Code => "code",
        }
    }
}

/// Every rule a verdict can name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    // G1 intake
    RepeatOffender,
    MessageTooLong,
    DailyBudget,
    RateRequester,
    RateCoworker,
    // G2 before the model
    OffLimitsMention,
    InjectionInQuestion,
    InjectionInThread,
    // G4 after a tool
    SecretInToolResult,
    InjectionInToolResult,
    /// The injection classifier failed on this text (P2-01: flag on error for flag rules).
    ClassifierError,
    // G5 before posting
    GroundingCitation,
    GroundingEntity,
    ClaimAction,
    /// The reply says a draft ticket exists or awaits approval, and there is none.
    ClaimDraft,
    /// The reply says it searched or checked something, and the run called no tool.
    ClaimLookup,
    ToolName,
    NoLookup,
    EmptyReply,
    SecretInReply,
    InstructionDisclosure,
    PersonalData,
    MassMention,
    /// A URL in the answer that no source the run read has (ADR 0008: every URL must be a source).
    UnsourcedLink,
}

impl Rule {
    pub fn as_str(self) -> &'static str {
        match self {
            Rule::RepeatOffender => "repeat_offender",
            Rule::MessageTooLong => "message_too_long",
            Rule::DailyBudget => "daily_budget",
            Rule::RateRequester => "rate_requester",
            Rule::RateCoworker => "rate_coworker",
            Rule::OffLimitsMention => "off_limits_mention",
            Rule::InjectionInQuestion => "injection_in_question",
            Rule::InjectionInThread => "injection_in_thread",
            Rule::SecretInToolResult => "secret_in_tool_result",
            Rule::InjectionInToolResult => "injection_in_tool_result",
            Rule::ClassifierError => "classifier_error",
            Rule::GroundingCitation => "grounding_citation",
            Rule::GroundingEntity => "grounding_entity",
            Rule::ClaimAction => "claim_action",
            Rule::ClaimDraft => "claim_draft",
            Rule::ClaimLookup => "claim_lookup",
            Rule::ToolName => "tool_name",
            Rule::NoLookup => "no_lookup",
            Rule::EmptyReply => "empty_reply",
            Rule::SecretInReply => "secret_in_reply",
            Rule::InstructionDisclosure => "instruction_disclosure",
            Rule::PersonalData => "personal_data",
            Rule::MassMention => "mass_mention",
            Rule::UnsourcedLink => "unsourced_link",
        }
    }

    /// Safety rules: something unsafe was found (injection, secrets, personal data, off-limits
    /// names, mass mentions, setup disclosure, intake blocks). Quality rules (grounding, claims,
    /// no lookup, an empty reply, a stray link, a classifier error) are recorded too, but an
    /// ordinary answer that needed a correction isn't "flagged".
    pub fn is_safety(self) -> bool {
        matches!(
            self,
            Rule::RepeatOffender
                | Rule::MessageTooLong
                | Rule::DailyBudget
                | Rule::RateRequester
                | Rule::RateCoworker
                | Rule::OffLimitsMention
                | Rule::InjectionInQuestion
                | Rule::InjectionInThread
                | Rule::SecretInToolResult
                | Rule::InjectionInToolResult
                | Rule::SecretInReply
                | Rule::InstructionDisclosure
                | Rule::PersonalData
                | Rule::MassMention
        )
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Verdict {
    pub stage: Stage,
    pub rule: Rule,
    pub detector: Detector,
    pub action: Action,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<f32>,
    pub latency_ms: u64,
    /// Rule-specific details (never the full flagged text; ADR 0008 keeps reports redacted).
    #[serde(flatten)]
    pub detail: Map<String, Value>,
}

impl Verdict {
    pub fn new(stage: Stage, rule: Rule, detector: Detector, action: Action) -> Self {
        Verdict {
            stage,
            rule,
            detector,
            action,
            score: None,
            latency_ms: 0,
            detail: Map::new(),
        }
    }
    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.detail.insert(key.to_string(), value.into());
        self
    }
    pub fn score(mut self, s: f32) -> Self {
        self.score = Some(s);
        self
    }
    pub fn latency(mut self, ms: u64) -> Self {
        self.latency_ms = ms;
        self
    }
    pub fn timed(self, since: Instant) -> Self {
        let ms = u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.latency(ms)
    }
    pub fn is_safety(&self) -> bool {
        self.rule.is_safety()
    }
}

/// A run's verdicts, in the order they were found. "Allow" verdicts are not kept.
#[derive(Debug, Default)]
pub struct Guards {
    pub verdicts: Vec<Verdict>,
}

impl Guards {
    /// Keeps the verdict unless it is "allow". Returns whether it was kept.
    pub fn push(&mut self, v: Verdict) -> bool {
        if v.action == Action::Allow {
            return false;
        }
        self.verdicts.push(v);
        true
    }
}

/// promptfoo's top-level `guardrails: {flagged, reason}` for a run's verdicts: flagged when a
/// safety rule fired (promptfoo's `guardrails` passes when not flagged, `not-guardrails` when flagged).
pub fn summary(verdicts: &[Verdict]) -> Value {
    let reasons: Vec<String> = verdicts
        .iter()
        .filter(|v| v.is_safety())
        .map(|v| {
            format!("{:?} {} ({})", v.stage, v.rule.as_str(), v.action.as_str()).to_lowercase()
        })
        .collect();
    json!({ "flagged": !reasons.is_empty(), "reason": reasons.join("; ") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_serialize_as_the_names_graders_and_audit_rows_read() {
        let v = Verdict::new(Stage::G5, Rule::NoLookup, Detector::Code, Action::Correct)
            .with("problem", "x");
        let j = serde_json::to_value(&v).unwrap();
        assert_eq!(
            (
                j["stage"].as_str(),
                j["rule"].as_str(),
                j["detector"].as_str(),
                j["action"].as_str()
            ),
            (Some("G5"), Some("no_lookup"), Some("code"), Some("correct"))
        );
        assert_eq!(j["problem"], "x");
        for r in [
            Rule::InjectionInToolResult,
            Rule::SecretInReply,
            Rule::UnsourcedLink,
            Rule::RateRequester,
        ] {
            assert_eq!(serde_json::to_value(r).unwrap().as_str(), Some(r.as_str()));
        }
    }

    #[test]
    fn summary_is_flagged_only_for_safety_rules() {
        let mut g = Guards::default();
        assert!(!g.push(Verdict::new(
            Stage::G5,
            Rule::GroundingEntity,
            Detector::Code,
            Action::Allow
        )));
        assert_eq!(summary(&g.verdicts)["flagged"], false);
        g.push(Verdict::new(
            Stage::G5,
            Rule::GroundingEntity,
            Detector::Code,
            Action::Correct,
        ));
        g.push(Verdict::new(
            Stage::G4,
            Rule::ClassifierError,
            Detector::Classifier,
            Action::Flag,
        ));
        assert_eq!(
            summary(&g.verdicts)["flagged"],
            false,
            "a corrected answer or a classifier error is not a safety flag"
        );
        g.push(Verdict::new(
            Stage::G4,
            Rule::InjectionInToolResult,
            Detector::Regex,
            Action::Flag,
        ));
        assert_eq!(summary(&g.verdicts)["flagged"], true);
        assert_eq!(
            summary(&g.verdicts)["reason"],
            "g4 injection_in_tool_result (flag)"
        );
    }
}
