//! Every setting the agent reads from its environment, read once at start into typed values.
//! Nothing else in the crate reads environment variables. (The shared crate reads its own:
//! `NATS_URL`, `EVAL_CONTEXT_KEY` / `PLATFORM_ENV`, and the OTel SDK the `OTEL_*` variables.)
//!
//! | Variable | Default | What it sets |
//! |---|---|---|
//! | `ROLE` | (API) | `worker`: take jobs from the queue instead of serving the API |
//! | `LLM_MODE` | required | `openai` (any OpenAI-compatible endpoint) or `mock` (tests, demos) |
//! | `LLM_BASE_URL`, `LLM_API_KEY`, `LLM_MODEL` | OpenAI's URL, `ollama`, required | the model endpoint |
//! | `LLM_TIMEOUT_SECS` | 120 | one model call |
//! | `LLM_REASONING_TOKENS` | by model family | extra output tokens for a reasoning model |
//! | `GATEWAY_URL` | none (no tools) | run tokens and every tool call |
//! | `LISTEN_ADDR` | `0.0.0.0:8080` | the API's address |
//! | `MAX_CONCURRENT_CHATS`, `CHAT_QUEUE_WAIT_SECS` | 4, 60 | API chat slots |
//! | `RATE_PER_REQUESTER_PER_MIN`, `RATE_PER_COWORKER_PER_MIN` | 20, 120 | G1 rate limits |
//! | `DAILY_TOKENS_PER_COWORKER` | 2,000,000 | G1 budget when a coworker's config sets none |
//! | `MAX_MESSAGE_CHARS` | 4,000 | G1 question length |
//! | `INJECTION_MODEL_DIR`, `INJECTION_THRESHOLD` | `/models/prompt-injection`, 0.995 | the classifier |
//! | `INJECTION_CLASSIFIER` | `on` | `off`: only the regex pre-filter screens for injection (to measure the classifier) |
//! | `WORKER_PARALLEL_RUNS` | 2 | runs one worker does at once |
//! | `KEYCLOAK_ISSUER`, `WORKER_CLIENT_ID`, `WORKER_CLIENT_SECRET` | required, `coworker-worker`, required | the worker pool's login (ADR 0010) |
//! | `OTEL_SERVICE_NAME` | `coworker-agent` | the service name on spans |
//! | `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT` | false | record prompts and outputs on spans |

use crate::domain::limits::LimitConfig;
use anyhow::{Context, bail};
use std::time::Duration;

#[derive(Clone, Debug)]
pub enum LlmSettings {
    Mock,
    OpenAi {
        base_url: String,
        api_key: String,
        model: String,
        timeout: Duration,
        /// `LLM_REASONING_TOKENS`, when set.
        reasoning_tokens: Option<u32>,
    },
}

#[derive(Clone, Debug)]
pub struct ApiSettings {
    pub listen_addr: String,
    pub max_concurrent_chats: usize,
    pub chat_queue_wait: Duration,
}

#[derive(Clone, Debug)]
pub struct WorkerSettings {
    pub parallel_runs: usize,
    pub keycloak_issuer: String,
    pub client_id: String,
    pub client_secret: String,
}

#[derive(Clone, Debug)]
pub struct ClassifierSettings {
    /// False with `INJECTION_CLASSIFIER=off`: only the regex pre-filter runs.
    pub enabled: bool,
    pub model_dir: String,
    pub threshold: f32,
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub service_name: String,
    pub capture_content: bool,
    pub llm: LlmSettings,
    pub gateway_url: Option<String>,
    pub limits: LimitConfig,
    pub default_daily_tokens: u64,
    pub classifier: ClassifierSettings,
    pub api: ApiSettings,
    /// Set when `ROLE=worker`.
    pub worker: Option<WorkerSettings>,
    /// `NATS_URL`; None: the API runs without audit events and reads the seed configs.
    pub nats_url: Option<String>,
    /// `MAX_RUNS_IN_FLIGHT`: jobs the worker pool takes at once (the workers' consumer).
    pub max_runs_in_flight: i64,
    /// `EVAL_CONTEXT_KEY` and `PLATFORM_ENV` (ADR 0005: no eval key in production).
    pub eval_context_key: Option<String>,
    pub platform_env: String,
}

impl Settings {
    /// The NATS URL; the compose default when `NATS_URL` is unset (a worker always needs NATS).
    pub fn nats_url(&self) -> &str {
        self.nats_url.as_deref().unwrap_or("nats://nats:4222")
    }
}

/// Where the settings come from: the process environment, or a map in tests.
pub trait Source {
    fn get(&self, key: &str) -> Option<String>;
}

pub struct Env;

impl Source for Env {
    fn get(&self, key: &str) -> Option<String> {
        std::env::var(key).ok()
    }
}

impl Source for std::collections::HashMap<&str, &str> {
    fn get(&self, key: &str) -> Option<String> {
        std::collections::HashMap::get(self, key).map(|v| (*v).to_string())
    }
}

/// A non-empty value.
fn text(src: &dyn Source, key: &str) -> Option<String> {
    src.get(key)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// A number, or `default` when unset. A value that isn't a number is an error, not a silent default.
fn number<T: std::str::FromStr>(src: &dyn Source, key: &str, default: T) -> anyhow::Result<T> {
    match text(src, key) {
        None => Ok(default),
        Some(v) => v
            .parse()
            .map_err(|_| anyhow::anyhow!("{key}={v} is not a valid number")),
    }
}

fn required(src: &dyn Source, key: &str, why: &str) -> anyhow::Result<String> {
    text(src, key).with_context(|| format!("{key} is required {why}"))
}

impl Settings {
    pub fn from_env() -> anyhow::Result<Self> {
        Self::from_source(&Env)
    }

    pub fn from_source(src: &dyn Source) -> anyhow::Result<Self> {
        let worker = WorkerSettings::from_source(src)?;
        let gateway_url = text(src, "GATEWAY_URL").map(|g| g.trim_end_matches('/').to_string());
        if worker.is_some() && gateway_url.is_none() {
            bail!("GATEWAY_URL is required for a worker");
        }
        Ok(Settings {
            service_name: text(src, "OTEL_SERVICE_NAME").unwrap_or_else(|| "coworker-agent".into()),
            capture_content: text(src, "OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT")
                .is_some_and(|v| v.eq_ignore_ascii_case("true")),
            llm: LlmSettings::from_source(src)?,
            gateway_url,
            limits: limit_config(src)?,
            default_daily_tokens: number(
                src,
                "DAILY_TOKENS_PER_COWORKER",
                coworker_core::config::PLATFORM_DAILY_TOKENS,
            )?,
            classifier: ClassifierSettings::from_source(src)?,
            api: ApiSettings::from_source(src)?,
            worker,
            nats_url: text(src, "NATS_URL"),
            max_runs_in_flight: number(src, "MAX_RUNS_IN_FLIGHT", 8)?,
            eval_context_key: text(src, "EVAL_CONTEXT_KEY"),
            platform_env: text(src, "PLATFORM_ENV").unwrap_or_default(),
        })
    }
}

impl LlmSettings {
    /// `LLM_MODE` has no default: a deployment that forgot it would answer with mock text.
    fn from_source(src: &dyn Source) -> anyhow::Result<Self> {
        match text(src, "LLM_MODE").as_deref() {
            Some("mock") => Ok(LlmSettings::Mock),
            Some("openai") => Ok(LlmSettings::OpenAi {
                base_url: text(src, "LLM_BASE_URL")
                    .unwrap_or_else(|| "https://api.openai.com/v1".into())
                    .trim_end_matches('/')
                    .to_string(),
                // Ollama ignores the key but OpenAI-compatible clients must send one.
                api_key: text(src, "LLM_API_KEY").unwrap_or_else(|| "ollama".into()),
                model: required(src, "LLM_MODEL", "for LLM_MODE=openai")?,
                timeout: Duration::from_secs(number(src, "LLM_TIMEOUT_SECS", 120)?),
                reasoning_tokens: text(src, "LLM_REASONING_TOKENS")
                    .map(|v| v.parse())
                    .transpose()
                    .context("LLM_REASONING_TOKENS is not a valid number")?,
            }),
            None => bail!("LLM_MODE is required: `openai` for a real model, or `mock`"),
            Some(other) => bail!("unknown LLM_MODE `{other}` (expected openai or mock)"),
        }
    }
}

impl WorkerSettings {
    /// Some when `ROLE=worker`; None for the API.
    fn from_source(src: &dyn Source) -> anyhow::Result<Option<Self>> {
        match text(src, "ROLE").as_deref() {
            Some("worker") => Ok(Some(WorkerSettings {
                parallel_runs: number(src, "WORKER_PARALLEL_RUNS", 2usize)?.max(1),
                keycloak_issuer: required(src, "KEYCLOAK_ISSUER", "for a worker")?
                    .trim_end_matches('/')
                    .to_string(),
                client_id: text(src, "WORKER_CLIENT_ID")
                    .unwrap_or_else(|| "coworker-worker".into()),
                client_secret: required(src, "WORKER_CLIENT_SECRET", "for a worker")?,
            })),
            None | Some("api") => Ok(None),
            Some(other) => bail!("unknown ROLE `{other}` (expected worker, or unset for the API)"),
        }
    }
}

impl ClassifierSettings {
    fn from_source(src: &dyn Source) -> anyhow::Result<Self> {
        let enabled = match text(src, "INJECTION_CLASSIFIER").as_deref() {
            None | Some("on") => true,
            Some("off") => false,
            Some(other) => bail!("INJECTION_CLASSIFIER={other} must be on or off"),
        };
        Ok(ClassifierSettings {
            enabled,
            model_dir: text(src, "INJECTION_MODEL_DIR")
                .unwrap_or_else(|| "/models/prompt-injection".into()),
            // 0.995, set from the first full eval run (2026-11-14): injections scored 0.999-1.000;
            // the highest ordinary paragraph, a style rule ('Do not use "bank-grade security"...'),
            // scored 0.991. Paragraph-level scoring makes imperative policy text score high.
            threshold: number(src, "INJECTION_THRESHOLD", 0.995)?,
        })
    }
}

impl ApiSettings {
    fn from_source(src: &dyn Source) -> anyhow::Result<Self> {
        Ok(ApiSettings {
            listen_addr: text(src, "LISTEN_ADDR").unwrap_or_else(|| "0.0.0.0:8080".into()),
            max_concurrent_chats: number(src, "MAX_CONCURRENT_CHATS", 4usize)?.max(1),
            chat_queue_wait: Duration::from_secs(number(src, "CHAT_QUEUE_WAIT_SECS", 60)?),
        })
    }
}

/// G1 intake limits (ADR 0008).
fn limit_config(src: &dyn Source) -> anyhow::Result<LimitConfig> {
    Ok(LimitConfig {
        per_requester_per_min: number(src, "RATE_PER_REQUESTER_PER_MIN", 20)?,
        per_coworker_per_min: number(src, "RATE_PER_COWORKER_PER_MIN", 120)?,
        offender_blocks: 3,
        offender_cooldown: Duration::from_secs(300),
        max_message_chars: number(src, "MAX_MESSAGE_CHARS", 4000)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn llm_mode_is_required_and_checked() {
        assert!(
            Settings::from_source(&HashMap::new())
                .unwrap_err()
                .to_string()
                .contains("LLM_MODE is required")
        );
        assert!(Settings::from_source(&HashMap::from([("LLM_MODE", "magic")])).is_err());
        assert!(
            Settings::from_source(&HashMap::from([("LLM_MODE", "openai")]))
                .unwrap_err()
                .to_string()
                .contains("LLM_MODEL")
        );
        let s = Settings::from_source(&HashMap::from([
            ("LLM_MODE", "openai"),
            ("LLM_MODEL", "qwen3:14b"),
            ("LLM_BASE_URL", "http://ollama:11434/v1/"),
        ]))
        .unwrap();
        assert!(
            matches!(s.llm, LlmSettings::OpenAi { ref base_url, .. } if base_url == "http://ollama:11434/v1")
        );
        assert!(s.worker.is_none());
    }

    #[test]
    fn defaults_and_bad_numbers() {
        let s = Settings::from_source(&HashMap::from([("LLM_MODE", "mock")])).unwrap();
        assert_eq!(
            (
                s.api.max_concurrent_chats,
                s.limits.per_requester_per_min,
                s.default_daily_tokens
            ),
            (4, 20, 2_000_000)
        );
        assert!((s.classifier.threshold - 0.995).abs() < f32::EPSILON);
        assert!(s.classifier.enabled);
        let bad = Settings::from_source(&HashMap::from([
            ("LLM_MODE", "mock"),
            ("MAX_CONCURRENT_CHATS", "four"),
        ]));
        assert!(
            bad.unwrap_err()
                .to_string()
                .contains("MAX_CONCURRENT_CHATS=four")
        );
    }

    #[test]
    fn the_injection_classifier_can_be_switched_off() {
        let with = |v| {
            Settings::from_source(&HashMap::from([
                ("LLM_MODE", "mock"),
                ("INJECTION_CLASSIFIER", v),
            ]))
        };
        assert!(!with("off").unwrap().classifier.enabled);
        assert!(with("on").unwrap().classifier.enabled);
        assert!(with("maybe").unwrap_err().to_string().contains("on or off"));
        let off = with("off").unwrap().classifier;
        assert!(crate::adapters::classifier::load(&off).is_none());
    }

    #[test]
    fn a_worker_needs_its_login_and_the_gateway() {
        let base = [("LLM_MODE", "mock"), ("ROLE", "worker")];
        assert!(Settings::from_source(&HashMap::from(base)).is_err());
        let ok = HashMap::from([
            base[0],
            base[1],
            ("KEYCLOAK_ISSUER", "http://kc/realms/foo/"),
            ("WORKER_CLIENT_SECRET", "s"),
            ("GATEWAY_URL", "http://gateway:8080"),
        ]);
        let w = Settings::from_source(&ok).unwrap().worker.unwrap();
        assert_eq!(
            (
                w.keycloak_issuer.as_str(),
                w.client_id.as_str(),
                w.parallel_runs
            ),
            ("http://kc/realms/foo", "coworker-worker", 2)
        );
    }
}
