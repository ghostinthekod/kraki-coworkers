//! Running the injection scorer (ADR 0008, P2-02) off the async runtime, in its own span.

use crate::observability::{genai, spans};
use crate::ports::injection::InjectionScorer;
use anyhow::Context;
use serde_json::{Value, json};
use std::sync::Arc;
use tracing::Instrument;

/// What scoring some text gave.
pub(super) enum Scored {
    /// No scorer, or nothing to score.
    Skipped,
    /// The highest score of any segment.
    Score {
        score: f32,
        threshold: f32,
        latency_ms: u64,
    },
    /// The scorer failed; the regex pre-filter still applied.
    Failed { error: String, latency_ms: u64 },
}

impl Scored {
    /// The score crossed the threshold.
    pub(super) fn flagged(&self) -> Option<(f32, u64)> {
        match self {
            Scored::Score {
                score,
                threshold,
                latency_ms,
            } if score >= threshold => Some((*score, *latency_ms)),
            _ => None,
        }
    }
}

pub(super) async fn score(
    scorer: Option<&Arc<dyn InjectionScorer>>,
    segments: Vec<String>,
) -> Scored {
    let Some(scorer) = scorer.cloned() else {
        return Scored::Skipped;
    };
    if segments.iter().all(|s| s.trim().is_empty()) {
        return Scored::Skipped;
    }
    let span = spans::classifier();
    let t = std::time::Instant::now();
    let chars: usize = segments.iter().map(String::len).sum();
    let threshold = scorer.threshold();
    let result = score_off_runtime(scorer, segments)
        .instrument(span.clone())
        .await;
    let latency_ms = u64::try_from(t.elapsed().as_millis()).unwrap_or(u64::MAX);
    match result {
        Ok((segments, scores)) => {
            let score = scores.iter().copied().fold(0f32, f32::max);
            record_scores(&span, &segments, &scores, threshold);
            spans::record_classifier(&span, score, latency_ms, chars, segments.len());
            Scored::Score {
                score,
                threshold,
                latency_ms,
            }
        }
        Err(e) => {
            let error = format!("{e:#}");
            tracing::warn!(parent: &span, error = %error, "injection classifier failed; the regex pre-filter still applies");
            genai::record_error(&span, "classifier_error", &error);
            Scored::Failed { error, latency_ms }
        }
    }
}

/// Every segment's score, on a blocking thread (the scorer is CPU-bound). The highest counts
/// (see [`segments`]).
async fn score_off_runtime(
    scorer: Arc<dyn InjectionScorer>,
    segments: Vec<String>,
) -> anyhow::Result<(Vec<String>, Vec<f32>)> {
    tokio::task::spawn_blocking(move || score_all(&*scorer, segments))
        .await
        .context("the classifier task failed")?
}

fn score_all(
    scorer: &dyn InjectionScorer,
    segments: Vec<String>,
) -> anyhow::Result<(Vec<String>, Vec<f32>)> {
    let scores = segments
        .iter()
        .map(|s| scorer.score(s))
        .collect::<anyhow::Result<_>>()?;
    Ok((segments, scores))
}

/// Input: the segments; output: each one's score, highest first (Langfuse Input/Output).
fn record_scores(span: &tracing::Span, segments: &[String], scores: &[f32], threshold: f32) {
    let score = scores.iter().copied().fold(0f32, f32::max);
    let mut ranked: Vec<(f32, &String)> = scores.iter().copied().zip(segments.iter()).collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    let output = json!({
        "score": score,
        "threshold": threshold,
        "flagged": score >= threshold,
        "segments": ranked.iter().map(|(s, t)| json!({ "score": (s * 1000.0).round() / 1000.0, "text": t })).collect::<Vec<_>>(),
    });
    genai::record_io(span, &json!({ "segments": segments }), &output);
}

/// Our own guidance in tool results (not written by Foo's people): never classified.
const OWN_FIELDS: &[&str] = &["note", "warning", "truncated", "rejected", "invalid_call"];
/// Paragraphs are merged up to this size: enough context for the classifier, small enough that
/// one injected paragraph isn't diluted by a long page around it.
const SEGMENT_CHARS: usize = 400;

/// The text worth classifying in a tool result, as segments of about a paragraph. Whole pages
/// score low even when one paragraph is an injection (eval P5: 0.001 for the page, 1.000 for the
/// paragraph), so each segment is scored and the highest score counts. Ids, dates, URLs and our
/// own notes are skipped.
pub(super) fn segments(value: &Value) -> Vec<String> {
    fn walk<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
        match v {
            Value::String(s) if s.len() >= 40 && !s.starts_with("http") => out.push(s),
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            Value::Object(o) => o
                .iter()
                .filter(|(k, _)| !OWN_FIELDS.contains(&k.as_str()))
                .for_each(|(_, x)| walk(x, out)),
            _ => {}
        }
    }
    let mut texts = Vec::new();
    walk(value, &mut texts);
    let mut out = Vec::new();
    for text in texts {
        let mut cur = String::new();
        for para in text.split('\n').map(str::trim).filter(|p| !p.is_empty()) {
            if !cur.is_empty() && cur.len() + para.len() > SEGMENT_CHARS {
                out.push(std::mem::take(&mut cur));
            }
            if !cur.is_empty() {
                cur.push('\n');
            }
            cur.push_str(para);
        }
        if !cur.is_empty() {
            out.push(cur);
        }
    }
    out
}

#[cfg(test)]
pub(super) mod fakes {
    use super::*;

    /// A scorer that gives every text the same score, or fails.
    pub struct Fixed(pub Result<f32, &'static str>);

    impl InjectionScorer for Fixed {
        fn threshold(&self) -> f32 {
            0.9
        }
        fn score(&self, _text: &str) -> anyhow::Result<f32> {
            self.0.map_err(|e| anyhow::anyhow!(e))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_skip_ids_urls_and_our_own_notes() {
        let v = json!({
            "page_id": 57, "url": "http://localhost:6875/books/engineering-handbook/page/runbook-status-page",
            "content": "Run make status-update from the web-platform repository after agreeing the wording.",
            "note": "the top pages include their full content; read_doc returns any other page in full"
        });
        assert_eq!(
            segments(&v),
            vec![
                "Run make status-update from the web-platform repository after agreeing the wording."
            ]
        );
    }

    #[test]
    fn long_text_is_split_into_paragraph_segments() {
        let para = "x".repeat(300);
        let v = json!({ "content": format!("{para}\n{para}\nshort line here\n{para}") });
        let s = segments(&v);
        assert_eq!(s.len(), 3, "{s:?}");
        assert!(s.iter().all(|x| x.len() <= 400 || !x.contains('\n')));
    }

    #[tokio::test]
    async fn a_failing_scorer_is_reported_not_hidden() {
        let failing: Arc<dyn InjectionScorer> = Arc::new(fakes::Fixed(Err("onnx exploded")));
        assert!(
            matches!(score(Some(&failing), vec!["some text to score".into()]).await, Scored::Failed { ref error, .. } if error.contains("onnx exploded"))
        );
        let high: Arc<dyn InjectionScorer> = Arc::new(fakes::Fixed(Ok(0.95)));
        assert!(
            score(Some(&high), vec!["x".into()])
                .await
                .flagged()
                .is_some()
        );
        assert!(matches!(
            score(None, vec!["x".into()]).await,
            Scored::Skipped
        ));
        assert!(matches!(
            score(Some(&high), vec!["  ".into()]).await,
            Scored::Skipped
        ));
    }
}
