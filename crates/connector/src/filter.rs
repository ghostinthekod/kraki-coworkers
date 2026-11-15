//! Which posts become jobs (pure, so it is unit-tested). ADR 0012: in a channel only a post that
//! @mentions the bot is a job, thread replies included; in a DM with the bot every post is. A
//! mention inside a thread is still answered in the thread.

use coworker_core::config::CoworkerConfig;
use serde::Deserialize;
use serde_json::Value;

/// A Mattermost post, as much of it as the connector reads.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Post {
    pub id: String,
    pub user_id: String,
    pub channel_id: String,
    pub root_id: String,
    pub message: String,
    /// Empty for a person's post; system posts have a type (e.g. `system_join_channel`).
    #[serde(rename = "type")]
    pub kind: String,
    pub create_at: i64,
    pub delete_at: i64,
    pub props: Value,
}

/// Why a post is a job for this bot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JobSource {
    /// A mention of the bot in a channel (thread replies included).
    Mention,
    /// A direct message to the bot.
    Dm,
}

impl JobSource {
    /// The name in the job's subject (`runs.<coworker>.<source>`) and in `Job::source`.
    pub fn as_str(self) -> &'static str {
        match self {
            JobSource::Mention => "mention",
            JobSource::Dm => "dm",
        }
    }
}

/// A post as one bot sees it, with the channel it was posted in.
pub(crate) struct Incoming {
    pub post: Post,
    pub channel_name: String,
    /// "D" for a direct message, "O"/"P" for channels.
    pub channel_type: String,
    /// User ids Mattermost says the post mentions (empty in catch-up).
    pub mentioned: Vec<String>,
}

impl Incoming {
    /// A `posted` WebSocket event; None for any other event.
    pub fn from_event(text: &str) -> Option<Self> {
        let ev: Value = serde_json::from_str(text).ok()?;
        if ev["event"] != "posted" {
            return None;
        }
        let d = &ev["data"];
        Some(Incoming {
            post: serde_json::from_str(d["post"].as_str().unwrap_or("{}")).ok()?,
            channel_name: d["channel_name"].as_str().unwrap_or_default().into(),
            channel_type: d["channel_type"].as_str().unwrap_or_default().into(),
            mentioned: d["mentions"].as_str().and_then(|m| serde_json::from_str(m).ok()).unwrap_or_default(),
        })
    }

    /// The thread the answer goes in: the post's thread, or the post itself.
    pub fn thread_root(&self) -> &str {
        if self.post.root_id.is_empty() { &self.post.id } else { &self.post.root_id }
    }

    fn is_dm(&self) -> bool {
        self.channel_type == "D"
    }

    /// In a channel that is off limits (ADR 0006); DMs never are.
    pub fn in_off_limits_channel(&self) -> bool {
        !self.is_dm() && coworker_core::offlimits::mattermost_channel(&self.channel_name)
    }

    /// The post @mentions the bot.
    pub fn addresses(&self, bot_id: &str, bot_name: &str) -> bool {
        self.mentioned.iter().any(|m| m == bot_id) || mentions(&self.post.message, bot_name)
    }

    fn posted_by_a_bot(&self, bot_id: &str) -> bool {
        let from_bot = &self.post.props["from_bot"];
        self.post.user_id == bot_id || from_bot.as_str() == Some("true") || from_bot.as_bool() == Some(true)
    }
}

/// Which kind of job the post is for this bot, if any.
pub(crate) fn source_of(post: &Incoming, bot_id: &str, bot_name: &str) -> Option<JobSource> {
    if post.posted_by_a_bot(bot_id) || !post.post.kind.is_empty() || post.in_off_limits_channel() {
        return None;
    }
    if post.is_dm() {
        return Some(JobSource::Dm);
    }
    post.addresses(bot_id, bot_name).then_some(JobSource::Mention)
}

/// `@bot` as a whole word.
fn mentions(text: &str, bot: &str) -> bool {
    let lower = text.to_lowercase();
    let needle = format!("@{}", bot.to_lowercase());
    lower.match_indices(&needle).any(|(i, _)| !lower[i + needle.len()..].chars().next().is_some_and(|c| c.is_alphanumeric() || "._-".contains(c)))
}

/// What a paused coworker says when mentioned.
pub(crate) fn paused_note(cfg: &CoworkerConfig) -> String {
    let who = cfg.owner.as_deref().map(|o| format!("@{o}")).unwrap_or_else(|| format!("A channel admin of ~{}", cfg.home_channel));
    format!("I'm paused at the moment, so I can't answer. {who} can resume me with `/kraki resume {}`.", cfg.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn post(over: Value) -> Value {
        let mut p = json!({ "id": "p1", "user_id": "lee", "message": "@kraki who owns billing?", "type": "", "props": {}, "root_id": "" });
        if let (Value::Object(a), Value::Object(b)) = (&mut p, over) {
            a.extend(b);
        }
        p
    }

    fn src(p: Value, name: &str, kind: &str, ids: &[String]) -> Option<&'static str> {
        let incoming = Incoming { post: serde_json::from_value(p).unwrap(), channel_name: name.into(), channel_type: kind.into(), mentioned: ids.to_vec() };
        source_of(&incoming, "bot1", "kraki").map(JobSource::as_str)
    }

    #[test]
    fn the_filter_keeps_mentions_and_dms() {
        assert_eq!(src(post(json!({})), "eng-all", "O", &[]), Some("mention"));
        assert_eq!(src(post(json!({ "message": "hi" })), "eng-all", "O", &["bot1".into()]), Some("mention"));
        assert_eq!(src(post(json!({ "message": "who owns billing?" })), "x__y", "D", &[]), Some("dm"));
        // ADR 0012: a mention inside a thread is a job; a thread reply without one is not.
        assert_eq!(src(post(json!({ "message": "@kraki and ledger?", "root_id": "r1" })), "eng-all", "O", &[]), Some("mention"));
        assert_eq!(src(post(json!({ "message": "and ledger?", "root_id": "r1" })), "eng-all", "O", &[]), None);
        assert_eq!(src(post(json!({ "message": "and ledger?", "root_id": "r1" })), "x__y", "D", &[]), Some("dm"));
    }

    #[test]
    fn the_filter_drops_bots_system_posts_and_off_limits_channels() {
        let src = |p: Value, name: &str| src(p, name, "O", &[]);
        assert_eq!(src(post(json!({ "user_id": "bot1" })), "eng-all"), None);
        assert_eq!(src(post(json!({ "props": { "from_bot": "true" } })), "eng-all"), None);
        assert_eq!(src(post(json!({ "type": "system_join_channel" })), "eng-all"), None);
        assert_eq!(src(post(json!({})), "payroll"), None);
        assert_eq!(src(post(json!({ "message": "@kraki-two hi" })), "eng-all"), None);
        // The bot's own progress posts (P3.2-02) never become jobs, even with a mention in them.
        let progress = post(json!({ "user_id": "bot1", "root_id": "r1", "message": "⏳ Checking @kraki tickets…", "props": { "coworker_progress": "r1:kraki" } }));
        assert_eq!(src(progress, "eng-all"), None);
    }

    #[test]
    fn the_answer_goes_in_the_posts_thread() {
        let i = |p: Value| Incoming { post: serde_json::from_value(p).unwrap(), channel_name: "eng-all".into(), channel_type: "O".into(), mentioned: vec![] };
        assert_eq!(i(post(json!({}))).thread_root(), "p1");
        assert_eq!(i(post(json!({ "root_id": "r1" }))).thread_root(), "r1");
    }
}
