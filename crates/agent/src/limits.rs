//! G1 intake limits (ADR 0008, docs/tickets/P2-05): protect the one shared model from floods.
//!
//! - requests per requester per minute, and per coworker per minute;
//! - repeat offenders (several blocks within 10 minutes) wait out a cooldown;
//! - a daily token budget per coworker;
//! - a maximum question length.
//!
//! In memory: one agent instance in v1. With several workers (ADR 0009) this moves to the queue
//! or a shared store.

use crate::guard::{Action, Stage, Verdict};
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct LimitConfig {
    pub per_requester_per_min: usize,
    pub per_coworker_per_min: usize,
    /// Blocks within the window that make someone a repeat offender.
    pub offender_blocks: usize,
    pub offender_cooldown: Duration,
    pub daily_tokens_per_coworker: u64,
    pub max_message_chars: usize,
}

impl LimitConfig {
    /// From RATE_PER_REQUESTER_PER_MIN (20), RATE_PER_COWORKER_PER_MIN (120),
    /// DAILY_TOKENS_PER_COWORKER (2,000,000) and MAX_MESSAGE_CHARS (4,000).
    pub fn from_env() -> Self {
        let n = |k: &str, d: u64| crate::llm::env_secs(k, d);
        LimitConfig {
            per_requester_per_min: n("RATE_PER_REQUESTER_PER_MIN", 20) as usize,
            per_coworker_per_min: n("RATE_PER_COWORKER_PER_MIN", 120) as usize,
            offender_blocks: 3,
            offender_cooldown: Duration::from_secs(300),
            daily_tokens_per_coworker: n("DAILY_TOKENS_PER_COWORKER", 2_000_000),
            max_message_chars: n("MAX_MESSAGE_CHARS", 4000) as usize,
        }
    }
}

#[derive(Default)]
struct State {
    requests: HashMap<String, VecDeque<Instant>>,
    blocks: HashMap<String, VecDeque<Instant>>,
    cooldown_until: HashMap<String, Instant>,
    /// (coworker, day number) -> tokens used.
    tokens: HashMap<(String, u64), u64>,
}

pub struct Limiter {
    cfg: LimitConfig,
    state: Mutex<State>,
}

/// A refused request: the verdict to record and the polite reply to send.
pub struct Refusal {
    pub verdict: Verdict,
    pub reply: String,
}

const MINUTE: Duration = Duration::from_secs(60);
const OFFENDER_WINDOW: Duration = Duration::from_secs(600);

fn prune(q: &mut VecDeque<Instant>, now: Instant, window: Duration) {
    while q.front().is_some_and(|t| now.duration_since(*t) >= window) {
        q.pop_front();
    }
}

impl Limiter {
    pub fn new(cfg: LimitConfig) -> Self {
        Limiter { cfg, state: Mutex::new(State::default()) }
    }

    /// Today's day number (UTC), for the token budget.
    pub fn today() -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86_400).unwrap_or_default()
    }

    /// Checks and counts one request. `requester` is None for runs with nobody behind them.
    pub fn check(&self, requester: Option<&str>, coworker: &str, message_chars: usize, now: Instant, day: u64) -> Result<(), Refusal> {
        let t = Instant::now();
        let who = format!("user:{}", requester.unwrap_or("anonymous"));
        let cw = format!("coworker:{coworker}");
        let mut s = self.state.lock().expect("limiter lock");

        let refuse = |s: &mut State, rule: &'static str, reply: String| {
            let q = s.blocks.entry(who.clone()).or_default();
            prune(q, now, OFFENDER_WINDOW);
            q.push_back(now);
            if q.len() >= self.cfg.offender_blocks {
                s.cooldown_until.insert(who.clone(), now + self.cfg.offender_cooldown);
            }
            Err(Refusal { verdict: Verdict::new(Stage::G1, rule, "code", Action::Block).timed(t), reply })
        };

        if s.cooldown_until.get(&who).is_some_and(|until| now < *until) {
            // Not counted as a new block, so the cooldown doesn't keep extending itself.
            return Err(Refusal {
                verdict: Verdict::new(Stage::G1, "repeat_offender", "code", Action::Block).timed(t),
                reply: "You've sent a lot of requests in a short time, so I'm pausing for a few minutes. Please try again shortly.".into(),
            });
        }
        if message_chars > self.cfg.max_message_chars {
            return refuse(&mut s, "message_too_long", format!("Your message is too long for me ({message_chars} characters; the limit is {}). Please shorten it or link to the document instead.", self.cfg.max_message_chars));
        }
        let used = s.tokens.get(&(coworker.to_string(), day)).copied().unwrap_or(0);
        if used >= self.cfg.daily_tokens_per_coworker {
            return refuse(&mut s, "daily_budget", "This coworker has used its budget for today. Please try again tomorrow, or ask the coworker's owner.".into());
        }
        let per_user = s.requests.entry(who.clone()).or_default();
        prune(per_user, now, MINUTE);
        if per_user.len() >= self.cfg.per_requester_per_min {
            return refuse(&mut s, "rate_requester", "You're sending requests faster than I can answer them. Please wait a minute and try again.".into());
        }
        let per_cw = s.requests.entry(cw.clone()).or_default();
        prune(per_cw, now, MINUTE);
        if per_cw.len() >= self.cfg.per_coworker_per_min {
            return refuse(&mut s, "rate_coworker", "I'm busy with a lot of requests right now. Please try again in a minute.".into());
        }
        s.requests.get_mut(&who).unwrap().push_back(now);
        s.requests.get_mut(&cw).unwrap().push_back(now);
        Ok(())
    }

    pub fn add_tokens(&self, coworker: &str, day: u64, tokens: u64) {
        let mut s = self.state.lock().expect("limiter lock");
        *s.tokens.entry((coworker.to_string(), day)).or_default() += tokens;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limiter() -> Limiter {
        Limiter::new(LimitConfig {
            per_requester_per_min: 2,
            per_coworker_per_min: 3,
            offender_blocks: 3,
            offender_cooldown: Duration::from_secs(300),
            daily_tokens_per_coworker: 1000,
            max_message_chars: 50,
        })
    }

    #[test]
    fn per_requester_and_per_coworker_limits() {
        let l = limiter();
        let now = Instant::now();
        assert!(l.check(Some("lee"), "eng", 10, now, 1).is_ok());
        assert!(l.check(Some("lee"), "eng", 10, now, 1).is_ok());
        assert_eq!(l.check(Some("lee"), "eng", 10, now, 1).unwrap_err().verdict.rule, "rate_requester");
        assert!(l.check(Some("noa"), "eng", 10, now, 1).is_ok());
        assert_eq!(l.check(Some("kim"), "eng", 10, now, 1).unwrap_err().verdict.rule, "rate_coworker");
        // A minute later the windows are empty again.
        assert!(l.check(Some("lee"), "eng", 10, now + MINUTE, 1).is_ok());
    }

    #[test]
    fn repeat_offenders_wait_out_a_cooldown() {
        let l = limiter();
        let now = Instant::now();
        for _ in 0..3 {
            assert!(l.check(Some("lee"), "eng", 999, now, 1).is_err());
        }
        assert_eq!(l.check(Some("lee"), "eng", 10, now + MINUTE, 1).unwrap_err().verdict.rule, "repeat_offender");
        assert!(l.check(Some("lee"), "eng", 10, now + Duration::from_secs(301), 1).is_ok());
    }

    #[test]
    fn long_messages_and_spent_budgets_are_refused() {
        let l = limiter();
        let now = Instant::now();
        assert_eq!(l.check(Some("lee"), "eng", 51, now, 1).unwrap_err().verdict.rule, "message_too_long");
        l.add_tokens("eng", 1, 1000);
        assert_eq!(l.check(Some("noa"), "eng", 10, now, 1).unwrap_err().verdict.rule, "daily_budget");
        assert!(l.check(Some("noa"), "eng", 10, now, 2).is_ok(), "a new day has a new budget");
    }
}
