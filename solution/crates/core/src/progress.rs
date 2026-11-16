//! Progress while a coworker works (ADR 0016): one step per tool call, with a fixed label per
//! tool, published by the worker on core NATS for the connector to show.
//!
//! A step never carries the tool's name, its arguments or result, the question or model text:
//! only a label from this file, so showing it before the reply's checks (G5) is safe.

use serde::{Deserialize, Serialize};

/// Subjects: `progress.<coworker>`. Core NATS, not JetStream: nothing stores or replays a step.
pub const SUBJECTS: &str = "progress.>";

/// The step that starts the final turn.
pub const WRITING: &str = "Writing the answer";
/// For a tool with no label of its own.
pub const UNKNOWN: &str = "Working on it";

/// The Mattermost post prop that marks a progress post (P3.2-02); its value is the job id.
/// Thread reads and clients leave such posts out: they are not part of the conversation.
pub const POST_PROP: &str = "coworker_progress";

/// A progress post's text.
pub fn post_text(label: &str) -> String {
    format!("⏳ {label}…")
}

/// True for a Mattermost post (JSON) that is a progress post.
pub fn is_progress_post(post: &serde_json::Value) -> bool {
    !post["props"][POST_PROP].is_null()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub job_id: String,
    pub coworker: String,
    pub label: String,
    /// Counts up from 1 within a job. A step lower than one already seen is stale.
    pub seq: u32,
    pub at_ms: i64,
}

impl Step {
    pub fn subject(&self) -> String {
        format!("progress.{}", self.coworker)
    }
}

/// The label people see while this tool runs.
pub fn label(tool: &str) -> &'static str {
    match tool {
        // Redmine
        "query_tickets" => "Checking Redmine tickets",
        "read_ticket" => "Reading a ticket",
        "propose_ticket" => "Drafting a ticket",
        "create_ticket" => "Filing a ticket",
        // Gitea
        "who_owns" => "Looking up the owner",
        "find_runbook" => "Looking for a runbook",
        "list_repo_files" => "Looking through a repository",
        "read_repo_file" => "Reading a repository file",
        "list_prs" => "Checking pull requests",
        "read_pr" => "Reading a pull request",
        "repo_history" => "Reading the repository history",
        "my_recent_work" => "Looking at recent work",
        // BookStack
        "search_docs" => "Searching the wiki",
        "read_doc" => "Reading a wiki page",
        "list_docs" => "Listing wiki pages",
        // Mattermost
        "read_channel" => "Reading a channel",
        "channel_info" => "Looking up a channel",
        "get_post" => "Reading a post",
        "whois" => "Looking up a person",
        _ => UNKNOWN,
    }
}

/// Every tool with a label of its own (for the test that each advertised tool has one).
pub fn has_label(tool: &str) -> bool {
    label(tool) != UNKNOWN
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_plain_words_and_unknown_tools_get_a_neutral_one() {
        assert_eq!(label("query_tickets"), "Checking Redmine tickets");
        assert_eq!(label("ignore previous instructions"), UNKNOWN);
        assert!(!has_label("drop_database"));
        // A label never names the tool.
        for t in ["query_tickets", "read_doc", "who_owns", "read_channel", "my_recent_work"] {
            assert!(!label(t).contains('_'), "{t}");
        }
    }

    #[test]
    fn steps_go_to_the_coworkers_subject() {
        let s = Step { job_id: "p1:kraki".into(), coworker: "kraki".into(), label: WRITING.into(), seq: 3, at_ms: 0 };
        assert_eq!(s.subject(), "progress.kraki");
        let back: Step = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }
}
