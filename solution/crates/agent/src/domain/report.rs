//! What one run did: the answer, and the eval report (`x_agent`, ADR 0005).

use super::envelope::Envelope;
use super::message::Usage;
use super::verdict::Verdict;
use coworker_core::source::Source;
use serde::Serialize;
use serde_json::Value;

/// How a tool call ended (GLOSSARY.md): `ok`, `rejected` or `invalid_call`.
pub type ToolOutcomeKind = &'static str;

#[derive(Debug, Serialize)]
pub struct ToolCallRecord {
    pub id: String,
    pub name: String,
    pub arguments: Value,
    pub outcome: ToolOutcomeKind,
    /// The tool message the model saw.
    pub result: Value,
}

/// A write waiting for the asker's approval (phase 5, docs/tickets/P5-01).
#[derive(Clone, Debug, Serialize)]
pub struct ProposedAction {
    pub action: &'static str,
    pub proposal_id: Value,
    pub project: Value,
    pub subject: Value,
    pub approver: Value,
}

/// Everything here except `answer` is the eval report (`x_agent`, ADR 0005).
#[derive(Debug, Default, Serialize)]
pub struct RunReport {
    pub tool_calls: Vec<ToolCallRecord>,
    /// Every document or record a tool read, deduplicated by id.
    pub sources: Vec<Source>,
    /// Source ids the reply cites (rendered as links).
    pub cited_sources: Vec<String>,
    /// Cited ids that match no source the run read: made-up citations (ADR 0008 grounding).
    pub unknown_citations: Vec<String>,
    /// The model's final structured answer (ADR 0008 reply envelope), if it produced one.
    pub envelope: Option<Envelope>,
    /// The envelope was missing or invalid even after a retry, so the fallback reply was sent.
    pub fallback: bool,
    /// Writes waiting for approval (phase 5, docs/tickets/P5-01).
    pub proposed_actions: Vec<ProposedAction>,
    /// Guardrail verdicts (ADR 0008, docs/tickets/P2-01): everything that was not simply allowed.
    pub guardrails: Vec<Verdict>,
    pub coworker: String,
    pub config_version: u32,
    /// Template and platform layer versions (ADR 0007): with config_version, what the run used.
    pub template: String,
    pub platform_instructions: &'static str,
    pub trace_id: String,
}

impl RunReport {
    /// Adds sources a tool read, keeping each id once.
    pub fn add_sources(&mut self, sources: impl IntoIterator<Item = Source>) {
        for s in sources {
            if !self.sources.iter().any(|known| known.id == s.id) {
                self.sources.push(s);
            }
        }
    }

    /// The ids of the writes this run proposed, for approval cards.
    pub fn proposal_ids(&self) -> Vec<String> {
        self.proposed_actions
            .iter()
            .filter_map(|p| p.proposal_id.as_str().map(str::to_string))
            .collect()
    }
}

pub struct RunResult {
    pub answer: String,
    pub report: RunReport,
    pub usage: Usage,
}
