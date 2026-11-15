//! Progress posts (ADR 0016, docs/tickets/P3.2-02): what a coworker is doing, in the thread the
//! answer will appear in, for every Mattermost client.
//!
//! - The first step of a job posts "⏳ Checking Redmine tickets…" in the thread, with the post prop
//!   `coworker_progress: <job id>`. Later steps edit that post, at most once a second; steps in
//!   between are merged, so only the latest shows.
//! - When the answer is posted, the progress post is deleted (or, if that fails, edited to
//!   "Done."). The answer is a new post because Mattermost notifies on new posts, not on edits.
//! - Steps arrive on core NATS (`progress.>`) and can be lost or late: a step lower than one
//!   already seen, or one for a job that's answered, is dropped.
//! - Which post belongs to which job is kept in memory and in the connector's KV bucket
//!   (`progress.<job>`), so a sweep can remove posts left behind by a crash or a restart.

use super::{Bot, Connector};
use coworker_core::progress::{self, Step};
use coworker_core::queue;
use futures::StreamExt;
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// At most one edit per job in this time.
const EDIT_EVERY: Duration = Duration::from_secs(1);
/// A progress post older than this is removed whatever the job's state (a crashed worker).
const MAX_AGE_MS: i64 = 10 * 60 * 1000;
const KEY_PREFIX: &str = "progress.";

/// One job's progress as the connector shows it.
pub(crate) struct Shown {
    channel_id: String,
    root_id: String,
    coworker: String,
    post_id: Option<String>,
    /// The highest step number seen.
    seq: u32,
    /// The latest step, and the one on the post now.
    label: String,
    shown: String,
    last_edit: Option<Instant>,
    /// A create or edit is in flight; the task doing it also handles a `done` that came meanwhile.
    busy: bool,
    /// The job is answered: no more posts; the progress post goes.
    done: bool,
    since: Instant,
}

impl Shown {
    fn new(channel_id: String, root_id: String, coworker: String) -> Self {
        Shown { channel_id, root_id, coworker, post_id: None, seq: 0, label: String::new(), shown: String::new(), last_edit: None, busy: false, done: false, since: Instant::now() }
    }
}

fn kv_key(job_id: &str) -> String {
    format!("{KEY_PREFIX}{}", queue::kv_key(job_id))
}

/// A new step for what is shown: false for a stale or late one.
fn accept(s: &mut Shown, step: &Step) -> bool {
    if s.done || step.seq <= s.seq {
        return false;
    }
    s.seq = step.seq;
    s.label = step.label.clone();
    true
}

/// Due for a create or an edit now.
fn due(s: &Shown, now: Instant) -> bool {
    !s.done && !s.busy && !s.label.is_empty() && s.label != s.shown && s.last_edit.is_none_or(|t| now.duration_since(t) >= EDIT_EVERY)
}

impl Connector {
    /// Follows `progress.>` and keeps each job's progress post up to date.
    pub(crate) async fn show_progress(self: Arc<Self>) {
        let mut sub = loop {
            match self.nats.subscribe(progress::SUBJECTS).await {
                Ok(s) => break s,
                Err(e) => {
                    tracing::warn!(error = %e, "couldn't subscribe to progress steps; retrying");
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        };
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        let mut sweep = tokio::time::interval(Duration::from_secs(30));
        loop {
            tokio::select! {
                m = sub.next() => match m {
                    Some(m) => match serde_json::from_slice::<Step>(&m.payload) {
                        Ok(step) => self.on_step(step).await,
                        Err(e) => tracing::debug!(error = %e, "not a progress step"),
                    },
                    None => {
                        tracing::warn!("the progress subscription ended");
                        return;
                    }
                },
                _ = tick.tick() => self.clone().flush().await,
                _ = sweep.tick() => self.sweep_progress().await,
            }
        }
    }

    async fn on_step(&self, step: Step) {
        {
            let mut map = self.progress.lock().await;
            if let Some(s) = map.get_mut(&step.job_id) {
                accept(s, &step);
                return;
            }
        }
        // The first step of a job: where to post it, and whether it's still worth posting.
        let st = queue::get_status(&self.status, &step.job_id).await;
        if st.channel_id.is_empty() {
            return;
        }
        let finished = st.replied || matches!(st.state.as_str(), "failed" | "expired");
        let mut map = self.progress.lock().await;
        let s = map.entry(step.job_id.clone()).or_insert_with(|| Shown::new(st.channel_id, st.root_id, step.coworker.clone()));
        if finished {
            s.done = true;
        } else {
            accept(s, &step);
        }
    }

    /// Creates or edits every progress post that is due.
    async fn flush(self: Arc<Self>) {
        let now = Instant::now();
        let work: Vec<(String, Option<String>, String, String, String, String)> = {
            let mut map = self.progress.lock().await;
            map.iter_mut()
                .filter(|(_, s)| due(s, now))
                .map(|(job, s)| {
                    s.busy = true;
                    (job.clone(), s.post_id.clone(), s.label.clone(), s.channel_id.clone(), s.root_id.clone(), s.coworker.clone())
                })
                .collect()
        };
        for (job, post_id, label, channel_id, root_id, coworker) in work {
            let c = self.clone();
            tokio::spawn(async move { c.show(job, post_id, label, channel_id, root_id, coworker).await });
        }
    }

    async fn show(&self, job: String, post_id: Option<String>, label: String, channel_id: String, root_id: String, coworker: String) {
        let Some(bot) = self.bot(&coworker).await else {
            if let Some(s) = self.progress.lock().await.get_mut(&job) {
                s.busy = false;
                s.done = true;
            }
            return;
        };
        let text = progress::post_text(&label);
        let result = match &post_id {
            None => {
                let body = json!({ "channel_id": channel_id, "root_id": root_id, "message": text, "props": { progress::POST_PROP: job } });
                self.mm_send(&bot, reqwest::Method::POST, "/api/v4/posts", Some(body)).await.map(|p| p["id"].as_str().map(str::to_string))
            }
            Some(id) => self.mm_send(&bot, reqwest::Method::PUT, &format!("/api/v4/posts/{id}/patch"), Some(json!({ "message": text }))).await.map(|_| None),
        };
        let ok = result.is_ok();
        let created = match result {
            Ok(c) => c,
            Err(e) => {
                tracing::debug!(job, error = %e, "couldn't show a progress step");
                None
            }
        };
        if let Some(id) = &created {
            let record = json!({ "post_id": id, "job_id": job, "coworker": coworker, "at_ms": queue::now_ms() });
            let _ = self.cursors.put(kv_key(&job), record.to_string().into()).await;
        }
        // The answer may have come in meanwhile: then this task removes the post.
        let remove = {
            let mut map = self.progress.lock().await;
            match map.get_mut(&job) {
                Some(s) => {
                    s.busy = false;
                    s.last_edit = Some(Instant::now());
                    if ok {
                        s.shown = label;
                    }
                    if created.is_some() {
                        s.post_id = created.clone();
                    }
                    if s.done { s.post_id.take() } else { None }
                }
                None => created,
            }
        };
        if let Some(id) = remove {
            self.remove_progress_post(&bot, &job, &id).await;
        }
    }

    /// The answer is posted: no more steps for this job, and its progress post goes.
    pub(crate) async fn end_progress(&self, bot: &Bot, job_id: &str) {
        let (post, known) = {
            let mut map = self.progress.lock().await;
            let known = map.contains_key(job_id);
            let s = map.entry(job_id.to_string()).or_insert_with(|| Shown::new(String::new(), String::new(), bot.coworker.clone()));
            s.done = true;
            // A create or edit in flight removes the post itself when it's done.
            (if s.busy { None } else { s.post_id.take() }, known)
        };
        // Not seen since this connector started (a restart): the post id is in KV, if there is one.
        let post = match (post, known) {
            (Some(p), _) => Some(p),
            (None, false) => self.saved_post(job_id).await.map(|(p, _, _)| p),
            (None, true) => None,
        };
        if let Some(id) = post {
            self.remove_progress_post(bot, job_id, &id).await;
        }
    }

    /// (post id, coworker, at_ms) saved for a job.
    async fn saved_post(&self, job_id: &str) -> Option<(String, String, i64)> {
        let bytes = self.cursors.get(kv_key(job_id)).await.ok().flatten()?;
        let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        Some((v["post_id"].as_str()?.to_string(), v["coworker"].as_str().unwrap_or_default().to_string(), v["at_ms"].as_i64().unwrap_or(0)))
    }

    async fn remove_progress_post(&self, bot: &Bot, job_id: &str, post_id: &str) {
        if let Err(e) = self.mm_send(bot, reqwest::Method::DELETE, &format!("/api/v4/posts/{post_id}"), None).await {
            // Never leave a stale "Checking…" behind.
            tracing::warn!(job = job_id, error = %e, "couldn't delete the progress post; marking it done");
            let _ = self.mm_send(bot, reqwest::Method::PUT, &format!("/api/v4/posts/{post_id}/patch"), Some(json!({ "message": "Done." }))).await;
        }
        let _ = self.cursors.delete(kv_key(job_id)).await;
    }

    /// Removes progress posts whose job is answered, failed or expired, or that are older than 10
    /// minutes (a crashed worker, a connector restart), and forgets old jobs.
    async fn sweep_progress(&self) {
        if let Ok(mut keys) = self.cursors.keys().await {
            let mut saved = Vec::new();
            while let Some(Ok(k)) = keys.next().await {
                if k.starts_with(KEY_PREFIX) {
                    saved.push(k);
                }
            }
            for key in saved {
                let Ok(Some(bytes)) = self.cursors.get(&key).await else { continue };
                let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else { continue };
                let (Some(job), Some(post)) = (v["job_id"].as_str(), v["post_id"].as_str()) else { continue };
                let st = queue::get_status(&self.status, job).await;
                let old = queue::now_ms() - v["at_ms"].as_i64().unwrap_or(0) > MAX_AGE_MS;
                if !(st.replied || matches!(st.state.as_str(), "failed" | "expired") || old) {
                    continue;
                }
                let Some(bot) = self.bot(v["coworker"].as_str().unwrap_or_default()).await else { continue };
                {
                    let mut map = self.progress.lock().await;
                    if let Some(s) = map.get_mut(job) {
                        if s.busy {
                            continue;
                        }
                        s.done = true;
                        s.post_id = None;
                    }
                }
                tracing::info!(job, "sweeping a progress post left behind");
                self.remove_progress_post(&bot, job, post).await;
            }
        }
        let max_age = Duration::from_millis(MAX_AGE_MS as u64);
        self.progress.lock().await.retain(|_, s| s.busy || s.since.elapsed() < max_age);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(seq: u32, label: &str) -> Step {
        Step { job_id: "p1:kraki".into(), coworker: "kraki".into(), label: label.into(), seq, at_ms: 0 }
    }

    #[test]
    fn late_and_out_of_order_steps_are_dropped() {
        let mut s = Shown::new("c".into(), "r".into(), "kraki".into());
        assert!(accept(&mut s, &step(2, "Looking for a runbook")));
        assert!(!accept(&mut s, &step(1, "Looking up the owner")));
        assert_eq!(s.label, "Looking for a runbook");
        s.done = true;
        assert!(!accept(&mut s, &step(3, "Writing the answer")));
    }

    #[test]
    fn edits_are_throttled_and_only_changes_are_shown() {
        let now = Instant::now();
        let mut s = Shown::new("c".into(), "r".into(), "kraki".into());
        assert!(!due(&s, now), "nothing to show yet");
        accept(&mut s, &step(1, "Looking up the owner"));
        assert!(due(&s, now), "the first step is shown at once");
        s.shown = s.label.clone();
        s.last_edit = Some(now);
        accept(&mut s, &step(2, "Writing the answer"));
        assert!(!due(&s, now + Duration::from_millis(400)), "at most one edit a second");
        assert!(due(&s, now + Duration::from_millis(1000)));
        s.busy = true;
        assert!(!due(&s, now + Duration::from_secs(2)), "one create or edit at a time");
        s.busy = false;
        s.done = true;
        assert!(!due(&s, now + Duration::from_secs(2)), "nothing after the answer");
    }
}
