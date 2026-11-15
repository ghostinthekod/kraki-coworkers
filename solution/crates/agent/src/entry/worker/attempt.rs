//! One try of a job: the run token, the config it was issued for, the intake limits, the tools
//! and the run itself, ending in an [`Outcome`]. What happens to the job afterwards is in
//! [`super::job`] and [`super::outcome`].

use super::Worker;
use super::outcome::Outcome;
use crate::adapters::audit::{self, RunIds};
use crate::adapters::gateway::{self, Gateway};
use crate::adapters::progress;
use crate::adapters::token_service::{self, Denied, Grant};
use crate::application::error::RunError;
use crate::application::run::{self, Deps, Question};
use crate::domain::limits::{Intake, daily_budget, today};
use crate::domain::message::Message;
use crate::domain::report::RunResult;
use crate::observability::{Parent, current_trace_id, current_traceparent};
use crate::ports::progress::ProgressStep;
use crate::ports::tools::Registry;
use coworker_core::config::CoworkerConfig;
use coworker_core::context::RunContext;
use coworker_core::queue::Job;
use std::time::{Duration, Instant};

impl Worker {
    /// One try: grant, config, intake limits, tools, the run.
    /// `admitted`: G1 already counted this job; set when this try gets past it.
    pub(super) async fn process(&self, job: &Job, admitted: &mut bool) -> Outcome {
        match self.try_process(job, admitted).await {
            Ok(outcome) | Err(outcome) => outcome,
        }
    }

    /// Each step either goes on or ends the try with its outcome (`Err`).
    async fn try_process(&self, job: &Job, admitted: &mut bool) -> Result<Outcome, Outcome> {
        let grant = self.grant(job).await?;
        let cfg = self.config(job, &grant).await?;
        let attempt = Attempt::new(job, &grant, cfg);
        if !*admitted {
            self.admit(&attempt, &grant).await?;
            *admitted = true;
        }
        let gateway = Gateway::new(
            self.http.clone(),
            format!("{}/mcp", self.gateway),
            grant.token.clone(),
            current_traceparent(),
        );
        let tools = gateway::registry(&gateway)
            .await
            .map_err(|e| Outcome::Unavailable(format!("gateway: {e}")))?;
        let result = self
            .run_with_progress(job, &attempt, &tools, messages(&grant))
            .await;
        Ok(self.conclude(&attempt, result, &gateway).await)
    }

    /// The run token for the job's post (ADR 0001, 0009), asked for with the pool's Keycloak
    /// login (cached for its 5 minutes). The worker names no person.
    async fn grant(&self, job: &Job) -> Result<Grant, Outcome> {
        let login = self
            .login
            .token(&self.http)
            .await
            .map_err(|e| Outcome::Unavailable(format!("Keycloak: {e}")))?;
        match token_service::request(
            &self.http,
            &self.gateway,
            &login,
            &job.post_id,
            &job.coworker,
            &job.job_id,
        )
        .await
        {
            Ok(grant) => Ok(grant),
            Err(denied) => {
                if matches!(denied, Denied::LoginRejected(_)) {
                    // Our Keycloak token was refused: drop it, so the retry logs in again.
                    self.login.forget().await;
                }
                Err(denied.into())
            }
        }
    }

    /// The config version the token was issued for: the run uses exactly that one.
    async fn config(&self, job: &Job, grant: &Grant) -> Result<CoworkerConfig, Outcome> {
        match self
            .configs
            .get(&job.coworker, grant.config_version())
            .await
        {
            Ok(Some(c)) => Ok(c),
            Ok(None) => Err(Outcome::Refused(None)),
            Err(e) => Err(Outcome::Unavailable(format!("config store: {e}"))),
        }
    }

    /// G1 (ADR 0008): the same intake limits as the API, now that we know who asked what.
    async fn admit(&self, a: &Attempt, grant: &Grant) -> Result<(), Outcome> {
        let intake = Intake {
            requester: a.ctx.requester.as_deref(),
            coworker: &a.cfg.id,
            message_chars: grant.question.chars().count(),
            daily_tokens: daily_budget(a.cfg.limits.daily_tokens, self.default_daily_tokens),
            now: Instant::now(),
            day: a.day,
        };
        let Err(refusal) = self.limits.check(&intake) else {
            return Ok(());
        };
        tracing::warn!(rule = refusal.verdict.rule.as_str(), coworker = a.cfg.id, requester = ?a.ctx.requester, "job refused at intake");
        audit::intake_refused(
            &refusal.verdict,
            &RunIds {
                trace_id: current_trace_id(),
                ..a.ids.clone()
            },
        )
        .await;
        Err(Outcome::Refused(Some(refusal.reply)))
    }

    /// The run, with its steps published on core NATS as it goes (ADR 0016). The publisher gets
    /// at most a second after the run to send what is queued, so no step follows the reply.
    async fn run_with_progress(
        &self,
        job: &Job,
        a: &Attempt,
        tools: &Registry,
        messages: Vec<Message>,
    ) -> Result<RunResult, RunError> {
        let (steps, publishing) =
            progress::publisher(self.nats.clone(), job.job_id.clone(), job.coworker.clone());
        let sink = move |step: ProgressStep| {
            let _ = steps.send(step);
        };
        let deps = Deps {
            model: &self.llm,
            tools,
            scorer: self.scorer.as_ref(),
            progress: Some(&sink),
        };
        let question = Question {
            config: &a.cfg,
            ctx: &a.ctx,
            messages,
            conversation_id: Some(&job.root_id),
            parent: Parent::current(),
        };
        let result = run::run(&deps, question).await;
        // Closing the channel ends the publisher once it has sent what is queued.
        drop(sink);
        let _ = tokio::time::timeout(Duration::from_secs(1), publishing).await;
        result
    }

    /// How the try ended. Verdicts go on record whether the run answered or failed (ADR 0013);
    /// a tool call the audit log couldn't record wasn't made, so that answer is not posted.
    async fn conclude(
        &self,
        a: &Attempt,
        result: Result<RunResult, RunError>,
        gateway: &Gateway,
    ) -> Outcome {
        match result {
            Ok(run) => {
                audit::verdicts(
                    &run.report.guardrails,
                    &RunIds {
                        trace_id: Some(run.report.trace_id.clone()),
                        ..a.ids.clone()
                    },
                )
                .await;
                if gateway.audit_failed() {
                    return Outcome::Unavailable("the audit log is unavailable".into());
                }
                self.limits.add_tokens(&a.cfg.id, a.day, run.usage.total());
                Outcome::Answered {
                    proposals: run.report.proposal_ids(),
                    text: run.answer,
                }
            }
            Err(e) => {
                audit::verdicts(
                    &e.verdicts,
                    &RunIds {
                        trace_id: Some(e.trace_id.clone()),
                        ..a.ids.clone()
                    },
                )
                .await;
                Outcome::from(&e)
            }
        }
    }
}

/// The thread so far (ADR 0011), read from Mattermost by the token service, as one labelled
/// message before the question. Never instructions, never earlier tool results.
fn messages(grant: &Grant) -> Vec<Message> {
    let mut messages: Vec<Message> = coworker_core::thread::message(&grant.thread)
        .map(Message::user)
        .into_iter()
        .collect();
    messages.push(Message::user(grant.question.clone()));
    messages
}

/// One try of a job, once its asker and coworker are known.
struct Attempt {
    cfg: CoworkerConfig,
    ctx: RunContext,
    /// Who and what, for the audit log.
    ids: RunIds,
    day: u64,
}

impl Attempt {
    fn new(job: &Job, grant: &Grant, cfg: CoworkerConfig) -> Self {
        let ctx = RunContext {
            coworker: cfg.id.clone(),
            requester: grant.requester.clone(),
            channel: grant.channel.clone(),
            config_version: None,
        };
        let ids = RunIds {
            run_id: grant.run_id.clone(),
            post_id: Some(job.post_id.clone()),
            job_id: Some(job.job_id.clone()),
            requester: ctx.requester.clone(),
            coworker: Some(cfg.id.clone()),
            config_version: Some(cfg.config_version),
            audience: ctx.channel.clone(),
            ..Default::default()
        };
        Attempt {
            cfg,
            ctx,
            ids,
            day: today(),
        }
    }
}
