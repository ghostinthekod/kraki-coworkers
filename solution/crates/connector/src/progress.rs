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

use crate::mattermost::Bot;
use crate::{Connector, until_ok};
use coworker_core::progress::{self, Step};
use coworker_core::queue;
use futures::StreamExt;
use reqwest::Method;
use serde::{Deserialize, Serialize};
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

/// One create or edit to make, taken while its job is marked busy.
struct Edit {
    job: String,
    post_id: Option<String>,
    label: String,
    channel_id: String,
    root_id: String,
    coworker: String,
}

/// A progress post as saved in the connector's KV bucket, so the sweep finds it after a restart.
#[derive(Serialize, Deserialize)]
struct Saved {
    post_id: String,
    job_id: String,
    #[serde(default)]
    coworker: String,
    #[serde(default)]
    at_ms: i64,
}

impl Connector {
    /// Follows `progress.>` and keeps each job's progress post up to date.
    pub(crate) async fn show_progress(self: Arc<Self>) {
        let mut sub = until_ok("couldn't subscribe to progress steps", || self.nats.subscribe(progress::SUBJECTS)).await;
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
        if let Some(s) = self.progress.lock().await.get_mut(&step.job_id) {
            accept(s, &step);
            return;
        }
        // The first step of a job: where to post it, and whether it's still worth posting.
        let st = queue::get_status(&self.status, &step.job_id).await;
        if st.channel_id.is_empty() {
            return;
        }
        let mut map = self.progress.lock().await;
        let s = map.entry(step.job_id.clone()).or_insert_with(|| Shown::new(st.channel_id.clone(), st.root_id.clone(), step.coworker.clone()));
        if st.is_over() {
            s.done = true;
        } else {
            accept(s, &step);
        }
    }

    /// Creates or edits every progress post that is due, each in its own task.
    async fn flush(self: Arc<Self>) {
        for edit in self.take_due(Instant::now()).await {
            tokio::spawn(self.clone().show(edit));
        }
    }

    /// The edits due now; their jobs are busy until the edit is done.
    async fn take_due(&self, now: Instant) -> Vec<Edit> {
        let mut map = self.progress.lock().await;
        map.iter_mut()
            .filter(|(_, s)| due(s, now))
            .map(|(job, s)| {
                s.busy = true;
                Edit { job: job.clone(), post_id: s.post_id.clone(), label: s.label.clone(), channel_id: s.channel_id.clone(), root_id: s.root_id.clone(), coworker: s.coworker.clone() }
            })
            .collect()
    }

    async fn show(self: Arc<Self>, e: Edit) {
        let Some(bot) = self.bot(&e.coworker).await else {
            if let Some(s) = self.progress.lock().await.get_mut(&e.job) {
                s.busy = false;
                s.done = true;
            }
            return;
        };
        let sent = self.send_step(&bot, &e).await;
        if let Err(err) = &sent {
            tracing::debug!(job = %e.job, error = %err, "couldn't show a progress step");
        }
        let created = sent.as_ref().ok().cloned().flatten();
        if let Some(id) = &created {
            self.save(&e, id).await;
        }
        let shown = sent.is_ok().then_some(e.label);
        if let Some(id) = self.edited(&e.job, shown, created).await {
            self.remove_progress_post(&bot, &e.job, &id).await;
        }
    }

    /// Creates the progress post (and returns its id) or edits it.
    async fn send_step(&self, bot: &Bot, e: &Edit) -> anyhow::Result<Option<String>> {
        let text = progress::post_text(&e.label);
        match &e.post_id {
            None => {
                let body = json!({ "channel_id": e.channel_id, "root_id": e.root_id, "message": text, "props": { progress::POST_PROP: e.job } });
                let post = self.mm.send(bot, Method::POST, "/api/v4/posts", Some(body)).await?;
                Ok(post["id"].as_str().map(str::to_string))
            }
            Some(id) => {
                self.mm.send(bot, Method::PUT, &format!("/api/v4/posts/{id}/patch"), Some(json!({ "message": text }))).await?;
                Ok(None)
            }
        }
    }

    async fn save(&self, e: &Edit, post_id: &str) {
        let saved = Saved { post_id: post_id.into(), job_id: e.job.clone(), coworker: e.coworker.clone(), at_ms: queue::now_ms() };
        let _ = self.cursors.put(kv_key(&e.job), serde_json::to_vec(&saved).unwrap_or_default().into()).await;
    }

    /// Records a finished create or edit. The answer may have come in meanwhile: then returns the
    /// post for this task to remove.
    async fn edited(&self, job: &str, shown: Option<String>, created: Option<String>) -> Option<String> {
        let mut map = self.progress.lock().await;
        let Some(s) = map.get_mut(job) else { return created };
        s.busy = false;
        s.last_edit = Some(Instant::now());
        if let Some(label) = shown {
            s.shown = label;
        }
        if created.is_some() {
            s.post_id = created;
        }
        if s.done { s.post_id.take() } else { None }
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
            (None, false) => self.saved(&kv_key(job_id)).await.map(|s| s.post_id),
            (None, true) => None,
        };
        if let Some(id) = post {
            self.remove_progress_post(bot, job_id, &id).await;
        }
    }

    async fn saved(&self, key: &str) -> Option<Saved> {
        let bytes = self.cursors.get(key).await.ok().flatten()?;
        serde_json::from_slice(&bytes).ok()
    }

    async fn remove_progress_post(&self, bot: &Bot, job_id: &str, post_id: &str) {
        if let Err(e) = self.mm.send(bot, Method::DELETE, &format!("/api/v4/posts/{post_id}"), None).await {
            // Never leave a stale "Checking…" behind.
            tracing::warn!(job = job_id, error = %e, "couldn't delete the progress post; marking it done");
            let _ = self.mm.send(bot, Method::PUT, &format!("/api/v4/posts/{post_id}/patch"), Some(json!({ "message": "Done." }))).await;
        }
        let _ = self.cursors.delete(kv_key(job_id)).await;
    }

    /// Removes progress posts left behind (see [`Self::sweep`]), and forgets old jobs.
    async fn sweep_progress(&self) {
        for key in self.saved_keys().await {
            self.sweep(&key).await;
        }
        let max_age = Duration::from_millis(MAX_AGE_MS as u64);
        self.progress.lock().await.retain(|_, s| s.busy || s.since.elapsed() < max_age);
    }

    async fn saved_keys(&self) -> Vec<String> {
        let Ok(keys) = self.cursors.keys().await else { return Vec::new() };
        keys.filter_map(|k| async move { k.ok().filter(|k| k.starts_with(KEY_PREFIX)) }).collect().await
    }

    /// Removes a saved progress post whose job is answered, failed or expired, or that is older
    /// than 10 minutes (a crashed worker, a connector restart).
    async fn sweep(&self, key: &str) {
        let Some(saved) = self.saved(key).await else { return };
        let old = queue::now_ms() - saved.at_ms > MAX_AGE_MS;
        if !old && !queue::get_status(&self.status, &saved.job_id).await.is_over() {
            return;
        }
        let Some(bot) = self.bot(&saved.coworker).await else { return };
        if let Some(s) = self.progress.lock().await.get_mut(&saved.job_id) {
            if s.busy {
                return;
            }
            s.done = true;
            s.post_id = None;
        }
        tracing::info!(job = %saved.job_id, "sweeping a progress post left behind");
        self.remove_progress_post(&bot, &saved.job_id, &saved.post_id).await;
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
