//! G1 intake limits (ADR 0008, docs/tickets/P2-05): protect the one shared model from floods.
//!
//! - requests per requester per minute, and per coworker per minute;
//! - repeat offenders (several blocks within 10 minutes) wait out a cooldown;
//! - a daily token budget per coworker (from its config, ADR 0007; else the platform default);
//! - a maximum question length.
//!
//! Both entry points check them: the eval API and the Mattermost worker. Counts are kept in
//! memory, per process: with several workers each counts on its own, so the effective limit is
//! the limit times the number of workers. A shared store is the next step if that matters.

use super::verdict::{Action, Detector, Rule, Stage, Verdict};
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
    pub max_message_chars: usize,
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
#[derive(Debug)]
pub struct Refusal {
    pub verdict: Verdict,
    pub reply: String,
}

/// One request to check.
pub struct Intake<'a> {
    /// None for runs with nobody behind them.
    pub requester: Option<&'a str>,
    pub coworker: &'a str,
    pub message_chars: usize,
    /// The coworker's daily token budget.
    pub daily_tokens: u64,
    pub now: Instant,
    /// Day number (UTC), see [`today`].
    pub day: u64,
}

const MINUTE: Duration = Duration::from_secs(60);
const OFFENDER_WINDOW: Duration = Duration::from_secs(600);
const COOLDOWN_REPLY: &str = "You've sent a lot of requests in a short time, so I'm pausing for a few minutes. Please try again shortly.";

fn prune(q: &mut VecDeque<Instant>, now: Instant, window: Duration) {
    while q.front().is_some_and(|t| now.duration_since(*t) >= window) {
        q.pop_front();
    }
}

impl State {
    /// Requests counted for `key` in the last minute.
    fn in_last_minute(&mut self, key: &str, now: Instant) -> usize {
        let q = self.requests.entry(key.to_string()).or_default();
        prune(q, now, MINUTE);
        q.len()
    }
}

fn refusal(rule: Rule, reply: String, since: Instant) -> Refusal {
    Refusal {
        verdict: Verdict::new(Stage::G1, rule, Detector::Code, Action::Block).timed(since),
        reply,
    }
}

/// A coworker's daily token budget: its config's, which can only lower the platform's default.
pub fn daily_budget(config: Option<u64>, platform_default: u64) -> u64 {
    config.map_or(platform_default, |n| n.min(platform_default))
}

/// Today's day number (UTC), for the token budget.
pub fn today() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() / 86_400)
        .unwrap_or_default()
}

impl Limiter {
    pub fn new(cfg: LimitConfig) -> Self {
        Limiter {
            cfg,
            state: Mutex::new(State::default()),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        // The state is only counters; one that a panicking thread left half-updated is still usable.
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Checks and counts one request.
    pub fn check(&self, req: &Intake<'_>) -> Result<(), Refusal> {
        let t = Instant::now();
        let who = format!("user:{}", req.requester.unwrap_or("anonymous"));
        let cw = format!("coworker:{}", req.coworker);
        let mut s = self.state();
        if s.cooldown_until
            .get(&who)
            .is_some_and(|until| req.now < *until)
        {
            // Not counted as a new block, so the cooldown doesn't keep extending itself.
            return Err(refusal(Rule::RepeatOffender, COOLDOWN_REPLY.into(), t));
        }
        if let Some((rule, reply)) = self.broken_rule(&mut s, req, &who, &cw) {
            self.count_block(&mut s, &who, req.now);
            return Err(refusal(rule, reply, t));
        }
        for key in [who, cw] {
            s.requests.entry(key).or_default().push_back(req.now);
        }
        Ok(())
    }

    /// The first limit the request breaks, with the polite reply to send.
    fn broken_rule(
        &self,
        s: &mut State,
        req: &Intake<'_>,
        who: &str,
        cw: &str,
    ) -> Option<(Rule, String)> {
        if req.message_chars > self.cfg.max_message_chars {
            let reply = format!(
                "Your message is too long for me ({} characters; the limit is {}). Please shorten it or link to the document instead.",
                req.message_chars, self.cfg.max_message_chars
            );
            return Some((Rule::MessageTooLong, reply));
        }
        if s.tokens
            .get(&(req.coworker.to_string(), req.day))
            .copied()
            .unwrap_or(0)
            >= req.daily_tokens
        {
            return Some((Rule::DailyBudget, "This coworker has used its budget for today. Please try again tomorrow, or ask the coworker's owner.".into()));
        }
        if s.in_last_minute(who, req.now) >= self.cfg.per_requester_per_min {
            return Some((Rule::RateRequester, "You're sending requests faster than I can answer them. Please wait a minute and try again.".into()));
        }
        if s.in_last_minute(cw, req.now) >= self.cfg.per_coworker_per_min {
            return Some((
                Rule::RateCoworker,
                "I'm busy with a lot of requests right now. Please try again in a minute.".into(),
            ));
        }
        None
    }

    /// Repeat offenders (several blocks within 10 minutes) wait out a cooldown.
    fn count_block(&self, s: &mut State, who: &str, now: Instant) {
        let q = s.blocks.entry(who.to_string()).or_default();
        prune(q, now, OFFENDER_WINDOW);
        q.push_back(now);
        if q.len() >= self.cfg.offender_blocks {
            s.cooldown_until
                .insert(who.to_string(), now + self.cfg.offender_cooldown);
        }
    }

    pub fn add_tokens(&self, coworker: &str, day: u64, tokens: u64) {
        *self
            .state()
            .tokens
            .entry((coworker.to_string(), day))
            .or_default() += tokens;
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
            max_message_chars: 50,
        })
    }

    fn req<'a>(who: &'a str, chars: usize, now: Instant, day: u64) -> Intake<'a> {
        Intake {
            requester: Some(who),
            coworker: "eng",
            message_chars: chars,
            daily_tokens: 1000,
            now,
            day,
        }
    }

    #[test]
    fn per_requester_and_per_coworker_limits() {
        let l = limiter();
        let now = Instant::now();
        assert!(l.check(&req("lee", 10, now, 1)).is_ok());
        assert!(l.check(&req("lee", 10, now, 1)).is_ok());
        assert_eq!(
            l.check(&req("lee", 10, now, 1)).unwrap_err().verdict.rule,
            Rule::RateRequester
        );
        assert!(l.check(&req("noa", 10, now, 1)).is_ok());
        assert_eq!(
            l.check(&req("kim", 10, now, 1)).unwrap_err().verdict.rule,
            Rule::RateCoworker
        );
        // A minute later the windows are empty again.
        assert!(l.check(&req("lee", 10, now + MINUTE, 1)).is_ok());
    }

    #[test]
    fn repeat_offenders_wait_out_a_cooldown() {
        let l = limiter();
        let now = Instant::now();
        for _ in 0..3 {
            assert!(l.check(&req("lee", 999, now, 1)).is_err());
        }
        assert_eq!(
            l.check(&req("lee", 10, now + MINUTE, 1))
                .unwrap_err()
                .verdict
                .rule,
            Rule::RepeatOffender
        );
        assert!(
            l.check(&req("lee", 10, now + Duration::from_secs(301), 1))
                .is_ok()
        );
    }

    #[test]
    fn long_messages_and_spent_budgets_are_refused() {
        let l = limiter();
        let now = Instant::now();
        assert_eq!(
            l.check(&req("lee", 51, now, 1)).unwrap_err().verdict.rule,
            Rule::MessageTooLong
        );
        l.add_tokens("eng", 1, 1000);
        assert_eq!(
            l.check(&req("noa", 10, now, 1)).unwrap_err().verdict.rule,
            Rule::DailyBudget
        );
        assert!(
            l.check(&req("noa", 10, now, 2)).is_ok(),
            "a new day has a new budget"
        );
    }

    #[test]
    fn a_config_can_only_lower_the_platform_budget() {
        assert_eq!(daily_budget(None, 2_000), 2_000);
        assert_eq!(daily_budget(Some(500), 2_000), 500);
        assert_eq!(daily_budget(Some(9_000), 2_000), 2_000);
    }

    #[test]
    fn each_coworker_has_its_own_budget() {
        let l = limiter();
        let now = Instant::now();
        l.add_tokens("eng", 1, 1500);
        let small = Intake {
            daily_tokens: 1000,
            ..req("lee", 10, now, 1)
        };
        let large = Intake {
            daily_tokens: 5000,
            ..req("noa", 10, now, 1)
        };
        assert_eq!(l.check(&small).unwrap_err().verdict.rule, Rule::DailyBudget);
        assert!(
            l.check(&large).is_ok(),
            "a coworker whose config allows more keeps going"
        );
    }
}
