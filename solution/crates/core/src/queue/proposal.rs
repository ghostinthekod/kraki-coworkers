//! Proposed writes in the `proposals` bucket (ADR 0001, phase 5).

use serde::{Deserialize, Serialize};

/// How a pending draft card starts. The agent looks for it in the thread to tell whether a draft
/// is really waiting for approval.
pub const PENDING_DRAFT_HEADLINE: &str = "**Draft ticket** for ";

/// A write the model proposed and only the person who asked can approve (ADR 0001, phase 5).
/// Kept in the `proposals` bucket; its status only moves forward, by compare-and-set.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Proposal {
    pub id: String,
    /// create_ticket
    pub action: String,
    pub coworker: String,
    pub coworker_name: String,
    /// The coworker's bot, which is also its user in the target system.
    pub bot: String,
    pub requester: String,
    pub project: String,
    pub project_name: String,
    pub subject: String,
    pub description: String,
    pub run_id: String,
    #[serde(default)]
    pub trace_id: Option<String>,
    pub created_ms: i64,
    pub expires_ms: i64,
    pub status: ProposalStatus,
    #[serde(default)]
    pub decided_by: Option<String>,
    #[serde(default)]
    pub issue_id: Option<u64>,
    #[serde(default)]
    pub issue_url: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

/// Where a proposal stands. It only moves forward: pending, then executing or rejected or
/// expired; executing ends approved or failed.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ProposalStatus {
    #[default]
    Pending,
    Executing,
    Approved,
    Rejected,
    Expired,
    Failed,
}

impl ProposalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ProposalStatus::Pending => "pending",
            ProposalStatus::Executing => "executing",
            ProposalStatus::Approved => "approved",
            ProposalStatus::Rejected => "rejected",
            ProposalStatus::Expired => "expired",
            ProposalStatus::Failed => "failed",
        }
    }
}

impl std::fmt::Display for ProposalStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Proposal {
    /// The card text for a proposal in its current state: the headline, the subject and the
    /// start of the description.
    pub fn card_text(&self) -> String {
        let desc: String = self.description.chars().take(600).collect();
        let quoted = if desc.is_empty() { String::new() } else { format!("\n> {}", desc.replace('\n', "\n> ")) };
        format!("{}\n**{}**{quoted}", self.headline(), self.subject)
    }

    fn headline(&self) -> String {
        let decided_by = self.decided_by.as_deref().unwrap_or_default();
        match self.status {
            ProposalStatus::Pending => format!("{PENDING_DRAFT_HEADLINE}{} · only @{} can approve it (expires in 24 hours)", self.project_name, self.requester),
            ProposalStatus::Executing => "**Draft ticket** (executing)".to_string(),
            ProposalStatus::Approved => format!(
                ":white_check_mark: **Filed** [#{} {}]({}) in {} · approved by @{decided_by}",
                self.issue_id.unwrap_or_default(),
                self.subject,
                self.issue_url.as_deref().unwrap_or_default(),
                self.project_name
            ),
            ProposalStatus::Rejected => format!(":no_entry_sign: **Not filed** · rejected by @{decided_by}"),
            ProposalStatus::Expired => "**Not filed** · the draft expired before anyone approved it".to_string(),
            ProposalStatus::Failed => format!(":warning: **Not filed** · Redmine refused it: {}", self.error.as_deref().unwrap_or_default()),
        }
    }
}
