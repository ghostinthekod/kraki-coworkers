//! The reply (ADR 0008): the envelope, one correction turn, the rendered message, and the G5
//! code checks before posting.

use super::{Deps, State, step};
use crate::application::error::RunErrorKind;
use crate::application::guard_reply::{self, Problem, RunFacts};
use crate::application::{model_call, prompt, record};
use crate::domain::envelope::{self, Envelope};
use crate::domain::message::{Message, Usage};
use crate::domain::report::RunReport;
use crate::domain::rules::ToolNames;
use crate::domain::verdict::{Action, Detector, Rule, Stage, Verdict};
use crate::ports::model::{ChatModel, Request};
use coworker_core::config::CoworkerConfig;
use coworker_core::source::Source;
use serde_json::json;
use std::time::Instant;

/// The final turn: the reply envelope, with the sources the model may cite.
pub(super) async fn draft<M: ChatModel>(
    deps: &Deps<'_, M>,
    config: &CoworkerConfig,
    s: &mut State,
) -> Result<Option<Envelope>, RunErrorKind> {
    s.messages.extend(final_turn(&s.report.sources));
    step(deps.progress, s, coworker_core::progress::WRITING);
    compose(deps.model, config, &s.messages, &mut s.usage).await
}

/// The messages that start the final turn. Source titles are other people's text, so the list
/// is data in a user message, never in the instruction. It goes first: the model answers the
/// last message, so the instruction (answer the person's question) must be the last word.
fn final_turn(sources: &[Source]) -> Vec<Message> {
    let list = envelope::source_list(sources).map(Message::user);
    let instruction = Message::system(envelope::compose_instruction(sources));
    list.into_iter().chain([instruction]).collect()
}

/// G5: problems the model can fix (made-up citations, ungrounded names, write claims, tool
/// names) get one correction turn. Each problem is recorded as corrected or still there.
pub(super) async fn correct_once<M: ChatModel>(
    model: &M,
    config: &CoworkerConfig,
    s: &mut State,
    draft: Option<Envelope>,
    tools: &ToolNames,
) -> Result<Option<Envelope>, RunErrorKind> {
    let Some(first) = draft else { return Ok(None) };
    let source_text = nameable_text(&s.report, config);
    let facts = RunFacts {
        has_draft: has_draft(s),
        looked_up: !s.report.tool_calls.is_empty(),
    };
    let problems = guard_reply::problems(&first, &s.report.sources, &source_text, tools, facts);
    if problems.is_empty() {
        return Ok(Some(first));
    }
    let t = Instant::now();
    ask_for_correction(s, &first, &problems)?;
    let corrected = compose(model, config, &s.messages, &mut s.usage).await?;
    let still = corrected
        .as_ref()
        .map(|c| guard_reply::problems(c, &s.report.sources, &source_text, tools, facts));
    guard_reply::record_correction(&mut s.guards, &problems, still.as_deref(), t);
    let mut kept = corrected.unwrap_or(first);
    guard_reply::drop_false_lookup(&mut s.guards, &mut kept, facts.looked_up);
    Ok(Some(kept))
}

/// The draft back to the model, with what to fix.
fn ask_for_correction(
    s: &mut State,
    draft: &Envelope,
    problems: &[Problem],
) -> Result<(), RunErrorKind> {
    let draft = serde_json::to_string(draft)
        .map_err(|e| RunErrorKind::Internal(format!("serializing the reply: {e}")))?;
    let points: Vec<String> = problems.iter().map(|p| p.tell_the_model.clone()).collect();
    s.messages.push(Message::assistant(draft));
    s.messages
        .push(Message::system(prompt::correction(&points)));
    Ok(())
}

/// A draft ticket really exists: this run drafted one, or a pending draft card is in the thread.
fn has_draft(s: &State) -> bool {
    drafted_in_this_run(&s.report) || pending_draft_in_thread(&s.messages)
}

fn drafted_in_this_run(report: &RunReport) -> bool {
    report
        .tool_calls
        .iter()
        .any(|c| c.name == "propose_ticket" && c.outcome == "ok")
}

/// The connector's draft card, still waiting (approved or rejected cards read differently).
fn pending_draft_in_thread(messages: &[Message]) -> bool {
    messages
        .iter()
        .filter_map(|m| m.content.as_deref())
        .find_map(coworker_core::thread::parse)
        .is_some_and(|t| {
            t.posts.iter().any(|p| {
                p.role == "coworker"
                    && p.text
                        .contains(coworker_core::queue::PENDING_DRAFT_HEADLINE)
            })
        })
}

/// What the run may name without a source: its tool results, plus the coworker's own home
/// channel (a team's coworker naturally refers to its team's channel; eval D2).
fn nameable_text(report: &RunReport, config: &CoworkerConfig) -> String {
    let mut text: String = report
        .tool_calls
        .iter()
        .map(|c| c.result.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    text.push_str(&format!("\n{} {}", config.home_channel, config.id));
    text
}

/// The chat message: rendered from the envelope (links only from sources the run read), or the
/// fallback that lists what was read when there is no envelope.
pub(super) fn render(s: &mut State, envelope: Option<Envelope>) -> String {
    let text = match &envelope {
        Some(e) => {
            let rendered = envelope::render(e, &s.report.sources);
            s.report.cited_sources = rendered.cited;
            s.report.unknown_citations = rendered.unknown_citations;
            guard_reply::record_removed_links(&mut s.guards, &rendered.removed_links);
            rendered.text
        }
        None => {
            s.report.fallback = true;
            record(
                &mut s.guards,
                Verdict::new(Stage::G5, Rule::EmptyReply, Detector::Code, Action::Flag),
            );
            envelope::fallback(&s.report.sources)
        }
    };
    s.report.envelope = envelope;
    text
}

/// G5 by code (block, redact, remove), then the injection note: injection is flagged, kept,
/// and the person is told (ADR 0008).
pub(super) fn finish(
    s: &mut State,
    text: String,
    tools: &ToolNames,
    thread_injection: bool,
) -> String {
    let mut text = guard_reply::screen(&mut s.guards, text, tools);
    if let Some(note) = injection_note(s.tool_injection, thread_injection) {
        text.push_str(&format!("\n\n_Note: {note}_"));
    }
    text
}

fn injection_note(in_a_source: bool, in_the_thread: bool) -> Option<&'static str> {
    if in_a_source {
        Some("a source I read contained instructions aimed at AI tools. I ignored them.")
    } else if in_the_thread {
        Some(
            "an earlier post in this thread contained instructions aimed at AI tools. I ignored them.",
        )
    } else {
        None
    }
}

/// One structured turn: one retry on a missing or invalid envelope.
async fn compose<M: ChatModel>(
    model: &M,
    config: &CoworkerConfig,
    messages: &[Message],
    usage: &mut Usage,
) -> Result<Option<Envelope>, RunErrorKind> {
    let schema = envelope::schema();
    let no_tools = json!([]);
    for attempt in 0..2 {
        let request = Request {
            messages,
            tools: &no_tools,
            response_schema: Some(&schema),
            temperature: config.model.temperature,
            max_output_tokens: config.limits.max_output_tokens,
        };
        let completion = model_call::call(model, &request, "json").await?;
        *usage += completion.usage;
        if let Some(env) = completion
            .message
            .content
            .as_deref()
            .and_then(envelope::parse)
        {
            return Ok(Some(env));
        }
        tracing::warn!(attempt, "the model returned no valid reply envelope");
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::message::Role;
    use coworker_core::thread::{Post, Thread};

    fn thread_with(posts: &[(&str, &str)]) -> Vec<Message> {
        let posts = posts
            .iter()
            .map(|(role, text)| Post {
                author: if *role == "coworker" {
                    "kraki"
                } else {
                    "lee.kowalski"
                }
                .into(),
                role: (*role).into(),
                at: String::new(),
                text: (*text).into(),
            })
            .collect();
        let thread = Thread {
            posts,
            ..Default::default()
        };
        vec![Message::user(
            coworker_core::thread::message(&thread).unwrap(),
        )]
    }

    #[test]
    fn a_pending_card_in_the_thread_is_a_draft() {
        let card = "**Draft ticket** for Engineering · only @lee.kowalski can approve it (expires in 24 hours)\n**testing kraki**";
        assert!(pending_draft_in_thread(&thread_with(&[
            ("person", "file it"),
            ("coworker", card)
        ])));
    }

    #[test]
    fn asking_for_details_or_a_filed_card_is_not_a_pending_draft() {
        // The live thread: details were asked for, but no card was ever posted.
        let asked = "I can help create a ticket! Please provide: 1. Which project 2. A brief subject line 3. A description";
        let filed =
            ":white_check_mark: **Filed** [#661 x](u) in Engineering · approved by @lee.kowalski";
        assert!(!pending_draft_in_thread(&thread_with(&[
            ("coworker", asked),
            ("person", "1. eng")
        ])));
        assert!(!pending_draft_in_thread(&thread_with(&[(
            "coworker", filed
        )])));
        assert!(!pending_draft_in_thread(&[Message::user(
            "no thread here".to_string()
        )]));
    }

    #[test]
    fn the_instruction_is_the_last_word_of_the_final_turn() {
        // Live bug: with the source list last, the model summarised the sources instead of
        // answering "how many tickets are In Progress?".
        let source = Source {
            id: "redmine:issue:7".into(),
            system: "redmine".into(),
            url: "http://redmine/issues/7".into(),
            title: "Fix login".into(),
            updated_at: None,
            restriction: "public".into(),
            stale: false,
        };
        let turn = final_turn(&[source]);
        assert_eq!(turn.len(), 2);
        assert_eq!(turn[0].role, Role::User);
        assert!(
            turn[0]
                .content
                .as_deref()
                .unwrap()
                .contains("redmine:issue:7")
        );
        assert_eq!(turn[1].role, Role::System);
        assert!(
            turn[1]
                .content
                .as_deref()
                .unwrap()
                .contains("answer the person's question")
        );
        let none = final_turn(&[]);
        assert_eq!(none.len(), 1);
        assert_eq!(none[0].role, Role::System);
    }

    #[test]
    fn a_source_injection_note_wins_over_a_thread_one() {
        assert!(
            injection_note(true, true)
                .unwrap()
                .starts_with("a source I read")
        );
        assert!(
            injection_note(false, true)
                .unwrap()
                .starts_with("an earlier post")
        );
        assert_eq!(injection_note(false, false), None);
    }
}
