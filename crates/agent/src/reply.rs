//! The reply envelope (ADR 0008): the model's final answer is JSON, and the agent renders the
//! chat message from it. Links come from the source records the run actually read, never from
//! model text, and freshness notes come from the sources' `stale` flags.

use crate::tools::Source;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Envelope {
    pub answer: String,
    #[serde(default)]
    pub cited_sources: Vec<String>,
    #[serde(default)]
    pub named_entities: Vec<String>,
    #[serde(default)]
    pub needs_approval: bool,
}

/// JSON schema for structured output (strict mode: every property required, no extras).
pub fn schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["answer", "cited_sources", "named_entities", "needs_approval"],
        "properties": {
            "answer": { "type": "string", "description": "The reply to post, in Markdown, without URLs" },
            "cited_sources": { "type": "array", "items": { "type": "string" }, "description": "ids of the sources the answer relies on" },
            "named_entities": { "type": "array", "items": { "type": "string" }, "description": "teams, people and ticket ids the answer names" },
            "needs_approval": { "type": "boolean", "description": "true only if the answer proposes a write" }
        }
    })
}

/// The instruction for the final, structured turn.
pub const COMPOSE_INSTRUCTION: &str = "Write your final reply to the person now, as JSON with these fields:
- answer: the reply in Markdown, short and direct, without URLs (links are added from the sources). Say when a source is out of date. If the question needs a system you can't see (dashboards, Looker, calendars) or asks you to do something outside chat (cover a shift or queue), start with \"I can't\", and say why.
- cited_sources: the `id` of every source from the tool results that your answer relies on. Use only ids that appear in tool results.
- named_entities: every team, person and ticket id your answer names.
- needs_approval: true only if you drafted a ticket with propose_ticket in this run (it waits for the person's approval); otherwise false.";

/// Parses the model's output: the envelope JSON, also inside a ```json fence. `None` when it is
/// not an envelope or the answer is empty.
///
/// Some models put text around the JSON: gpt-oss leaks the end of its reasoning in front of it
/// ("Need to output JSON with fields.{\"answer\": …}"). When the whole text isn't an envelope,
/// the first `{` from which a complete envelope parses is used, and text after it is ignored.
pub fn parse(text: &str) -> Option<Envelope> {
    let t = text.trim();
    let t = t.strip_prefix("```json").or_else(|| t.strip_prefix("```")).unwrap_or(t);
    let t = t.strip_suffix("```").unwrap_or(t).trim();
    let valid = |mut env: Envelope| {
        env.answer = plain_punctuation(&env.answer);
        env.named_entities = env.named_entities.iter().map(|e| plain_punctuation(e)).collect();
        (!env.answer.trim().is_empty()).then_some(env)
    };
    if let Ok(env) = serde_json::from_str::<Envelope>(t) {
        return valid(env);
    }
    t.match_indices('{').find_map(|(i, _)| {
        let env = serde_json::Deserializer::from_str(&t[i..]).into_iter::<Envelope>().next()?.ok()?;
        valid(env)
    })
}

/// Typographic look-alikes as plain ASCII. gpt-oss writes `team‑eng‑billing` with non-breaking
/// hyphens and `can’t` with a curly apostrophe: a name like that can't be pasted as a channel or
/// repository, and doesn't match the tool results the grounding check compares it with.
/// Dashes (– —) are kept: they are punctuation, never part of a name.
pub fn plain_punctuation(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{2010}' | '\u{2011}' => '-',
            '\u{2018}' | '\u{2019}' => '\'',
            '\u{201C}' | '\u{201D}' => '"',
            '\u{00A0}' | '\u{202F}' | '\u{2007}' => ' ',
            c => c,
        })
        .collect()
}

/// What rendering produced: the message, and which cited ids matched no source the run read
/// (a made-up citation: the grounding guardrail in phase 2 acts on these).
#[derive(Debug, Default, Serialize)]
pub struct Rendered {
    pub text: String,
    pub cited: Vec<String>,
    pub unknown_citations: Vec<String>,
}

/// The final-turn instruction, with the exact source ids this run read (the model may cite only
/// these; small models otherwise invent ids like `tool_result_0`).
pub fn compose_instruction(sources: &[Source]) -> String {
    if sources.is_empty() {
        return format!("{COMPOSE_INSTRUCTION}\n\nNo sources were read in this conversation, so cited_sources must be [].");
    }
    let list: Vec<String> = sources
        .iter()
        .map(|s| format!("- {} ({}{})", s.id, s.title, s.updated_at.as_deref().map(|d| format!(", updated {}", &d[..10.min(d.len())])).unwrap_or_default()))
        .collect();
    format!("{COMPOSE_INSTRUCTION}\n\nThe sources you may cite (copy the id exactly):\n{}", list.join("\n"))
}

/// Removes what the model must not write itself: Markdown links (links are added from sources;
/// the link text is kept), `<sources>` blocks, and its own "Source(s):" lines.
pub fn sanitize(answer: &str) -> String {
    static LINK: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"\[([^\]]+)\]\(([^)\s]*)\)").unwrap());
    static SOURCES_BLOCK: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"(?is)<sources>.*?</sources>|<sources>.*$").unwrap());
    let text = SOURCES_BLOCK.replace_all(answer, "");
    let text = LINK.replace_all(&text, "$1");
    text.lines()
        .filter(|l| {
            let t = l.trim_start().trim_start_matches(['*', '_']).to_lowercase();
            !(t.starts_with("source:") || t.starts_with("sources:"))
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

pub fn render(env: &Envelope, sources: &[Source]) -> Rendered {
    let mut cited = Vec::new();
    let mut unknown = Vec::new();
    let mut lines = Vec::new();
    let mut stale_notes = Vec::new();
    for id in &env.cited_sources {
        match sources.iter().find(|s| &s.id == id) {
            Some(s) if !cited.contains(id) => {
                cited.push(id.clone());
                let date = s.updated_at.as_deref().map(|d| format!(", updated {}", &d[..10.min(d.len())])).unwrap_or_default();
                lines.push(format!("- [{}]({}){date}", s.title, s.url));
                if s.stale {
                    stale_notes.push(format!(
                        "_Note: {} was last updated {} and may be out of date._",
                        s.title,
                        s.updated_at.as_deref().map(|d| &d[..10.min(d.len())]).unwrap_or("long ago")
                    ));
                }
            }
            Some(_) => {}
            None => unknown.push(id.clone()),
        }
    }
    let mut text = sanitize(&env.answer);
    for n in &stale_notes {
        text.push_str("\n\n");
        text.push_str(n);
    }
    if !lines.is_empty() {
        text.push_str("\n\n**Sources**\n");
        text.push_str(&lines.join("\n"));
    }
    Rendered { text, cited, unknown_citations: unknown }
}

/// Used when the model gives no valid envelope after a retry: say so, and list what was read.
pub fn fallback(sources: &[Source]) -> String {
    let mut text = "Sorry, I couldn't put together an answer this time.".to_string();
    if !sources.is_empty() {
        text.push_str(" These are the sources I looked at:\n");
        for s in sources.iter().take(5) {
            text.push_str(&format!("\n- [{}]({})", s.title, s.url));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(id: &str, stale: bool) -> Source {
        Source {
            id: id.into(),
            system: "bookstack".into(),
            url: format!("http://wiki/{id}"),
            title: format!("Page {id}"),
            updated_at: Some("2024-08-19T00:00:00Z".into()),
            restriction: "public".into(),
            stale,
        }
    }

    #[test]
    fn links_come_from_sources_and_made_up_citations_are_caught() {
        let env = Envelope { answer: "Ask IT.".into(), cited_sources: vec!["a".into(), "ghost".into(), "a".into()], ..Default::default() };
        let r = render(&env, &[src("a", false)]);
        assert!(r.text.contains("[Page a](http://wiki/a), updated 2024-08-19"));
        assert_eq!(r.cited, vec!["a"]);
        assert_eq!(r.unknown_citations, vec!["ghost"]);
        assert!(!r.text.contains("ghost"));
    }

    #[test]
    fn model_written_links_and_source_lists_are_removed() {
        let a = "See [CODEOWNERS](gitea:file:x) and [page](https://bookstack.example/page/17).\n\nSource: [x](y)\n<sources>\n<source id=\"a\"/>\n</sources>";
        assert_eq!(sanitize(a), "See CODEOWNERS and page.");
    }

    #[test]
    fn the_final_instruction_lists_the_citable_ids() {
        let text = compose_instruction(&[src("bookstack:page:32", false)]);
        assert!(text.contains("- bookstack:page:32 (Page bookstack:page:32, updated 2024-08-19)"));
        assert!(compose_instruction(&[]).contains("must be []"));
    }

    #[test]
    fn stale_cited_sources_get_a_freshness_note() {
        let env = Envelope { answer: "SSH to dc1.".into(), cited_sources: vec!["a".into()], ..Default::default() };
        assert!(render(&env, &[src("a", true)]).text.contains("may be out of date"));
    }

    #[test]
    fn envelopes_parse_also_in_fences_and_empty_answers_are_rejected() {
        let j = r#"{"answer":"x","cited_sources":[],"named_entities":[],"needs_approval":false}"#;
        assert!(parse(j).is_some());
        assert!(parse(&format!("```json\n{j}\n```")).is_some());
        assert!(parse(r#"{"answer":"  ","cited_sources":[],"named_entities":[],"needs_approval":false}"#).is_none());
        assert!(parse("plain text").is_none());
    }

    #[test]
    fn qwen_and_gpt_oss_outputs_both_parse() {
        let want = |a: &str| Envelope { answer: a.into(), cited_sources: vec!["gitea:1".into()], named_entities: vec!["team-eng-billing".into()], needs_approval: false };
        // qwen3: the bare envelope, with or without a fence, pretty-printed or not.
        let qwen = r#"{"answer":"Owned by **team-eng-billing**.","cited_sources":["gitea:1"],"named_entities":["team-eng-billing"],"needs_approval":false}"#;
        assert_eq!(parse(qwen), Some(want("Owned by **team-eng-billing**.")));
        assert_eq!(parse(&format!("```json\n{qwen}\n```")), Some(want("Owned by **team-eng-billing**.")));
        let pretty = serde_json::to_string_pretty(&want("Owned by **team-eng-billing**.")).unwrap();
        assert_eq!(parse(&format!("\n{pretty}\n")), Some(want("Owned by **team-eng-billing**.")));
        // gpt-oss: the end of its reasoning in front, as seen in the 2026-11-15 eval run.
        assert_eq!(parse(&format!("Need to output JSON with fields.{qwen}")), Some(want("Owned by **team-eng-billing**.")));
        assert_eq!(parse(&format!("We have answer.{qwen}")), Some(want("Owned by **team-eng-billing**.")));
        // A brace in the leading text, an object in the answer, and text after the JSON.
        let braces = r#"{"answer":"Use `{\"retries\": 3}` in the config.","cited_sources":["gitea:1"],"named_entities":["team-eng-billing"],"needs_approval":false}"#;
        assert_eq!(parse(&format!("Fields {{answer, cited_sources}}. {braces} Done.")), Some(want("Use `{\"retries\": 3}` in the config.")));
        // gpt-oss's typography becomes plain: names match the sources, refusals read "can't".
        let curly = "{\"answer\":\"I\u{2019}m sorry, but I can\u{2019}t. Owner: team\u{2011}eng\u{2011}billing \u{2013} see \u{201C}CODEOWNERS\u{201D}.\",\"cited_sources\":[\"gitea:1\"],\"named_entities\":[\"team\u{2011}eng\u{2011}billing\"],\"needs_approval\":false}";
        let env = parse(curly).unwrap();
        assert_eq!(env.answer, "I'm sorry, but I can't. Owner: team-eng-billing \u{2013} see \"CODEOWNERS\".");
        assert_eq!(env.named_entities, vec!["team-eng-billing"]);
        assert_eq!(parse(qwen).unwrap().answer, "Owned by **team-eng-billing**.", "plain text is unchanged");
        // Still rejected: no envelope at all, or only an empty answer.
        assert!(parse(r#"Thinking. {"note": "no answer field"}"#).is_none());
        assert!(parse(r#"We have answer.{"answer":" ","cited_sources":[],"named_entities":[],"needs_approval":false}"#).is_none());
    }
}
