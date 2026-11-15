---
status: proposed
---

# Metrics: facts on the trace, one run record in Postgres, eval numbers in the viewer, Prometheus only in production

The metrics research (`docs/research/agent-metrics.md`) found that we measure answer correctness well in evals, but not *why* runs fail or how the platform behaves in production:

- Context-window pressure, turn-limit hits and fallback replies are a log line or nothing.
- No event records how a run ended. The reply kind is only on the connector's span and in the short-lived `job-status` bucket.
- There are no OpenTelemetry metrics anywhere, and Langfuse discards any that are sent to it ([Langfuse FAQ](https://langfuse.com/faq/all/opentelemetry-logs-metrics-span-links)).

The candidate metrics are of four different kinds, and no single store suits all of them:

| Kind | Examples | Question it answers |
|---|---|---|
| A fact about one run | largest prompt ÷ window, tool calls, turn-limit hit, queue wait, how it ended | "Why did *this* run go wrong?" |
| A number across eval runs | pass^3, flaky cases, refusal correctness, guardrail false flags | "Is this change better or worse?" |
| A count over production runs | degraded-answer rate, p95 time to answer, proposal approval rate, adoption, stale pages cited | "How is the platform doing this week?" |
| A live health signal | queue backlog, error spike, model latency now | "Is something wrong right now?" |

We decided: **each kind has one home.**

1. **Facts about one run go on the trace and in the run report.** The agent and worker set them as span attributes (the OpenTelemetry GenAI names where one exists, `coworker.*` otherwise) and add the same fields to `x_agent`. So Langfuse shows them per trace and evals can grade them. Nothing is aggregated here.
2. **Numbers across eval runs are computed by the eval harness and shown in the eval viewer.** They are also pushed to Langfuse as scores, as `push_langfuse_scores.js` already does. The run files stay the source.
3. **Counts over production runs come from one content-free `run_finished` event per run.** It goes through the audit pipeline (NATS `AUDIT` → auditor, ADR 0013), but into its own Postgres table, `run_metrics`, not into `audit_events`. The auditor shows the numbers on a "Platform numbers" page next to the alerts (ADR 0014).
4. **Live health signals are OpenTelemetry metrics exported to Prometheus, in production only** (P6-01), with labels from a short fixed list. They are not built for the local stack.

## The `run_finished` event

One per run, written by the worker when the job ends, however it ends (eval runs write none):

| Field | Meaning |
|---|---|
| `run_id`, `trace_id`, `coworker`, `config_version`, `template`, `platform` | which run, and the setup that answered |
| `source` | `mention`, `dm`, `thread` or `app` |
| `outcome` | `answer`, `refusal`, `fallback`, `failed`, `expired` or `timeout` |
| `queue_ms`, `first_step_ms`, `run_ms`, `answer_ms` | time waiting in `RUNS`, to the first progress step, running, and from the post to the reply |
| `model_calls`, `tool_calls`, `tools_rejected`, `tools_invalid`, `repeated_calls`, `turn_limit_hit` | how the run used its tools |
| `max_prompt_tokens`, `context_window`, `tokens_in`, `tokens_out` | context pressure and token use |
| `stale_cited` | ids of the stale sources the reply cited (ids only) |
| `proposals` | how many writes it proposed |

**No requester, no channel name, no text.** Counts per person are not needed here: adoption by person (distinct requesters) already comes from `token_issued` in the audit log, under its rules.

## Why a separate table

- **Different purpose.** `audit_events` answers "who did what" and is kept up to 2 years under the audit rules (ADR 0013). `run_metrics` holds no personal data, is queried for totals, and is kept **90 days**.
- **One pipeline.** It reuses the `AUDIT` stream, the auditor's writer and its Postgres. The worker doesn't learn a new store, and an outage queues events in the stream as it does for the audit log.
- **Not fail-closed.** Audit events that guard an action are written before the action (ADR 0013). `run_finished` is written after the reply, and a lost one costs a data point, not a missing record. A failed publish is logged and the reply is not held back.

## Considered options

- **Langfuse as the production metrics store** (scores on production traces). Rejected as the main home:
  - Langfuse is in the optional observability profile (P0-04), so production numbers would disappear whenever it isn't running;
  - its dashboards are built for traces and evals, not for p95 or rate alerts;
  - traces keep the question text, so production quality numbers would sit next to content.

  It stays the place to *read* one run, with the facts from part 1 on its traces.
- **Health data in `audit_events`.** Rejected: mixes personal-data records kept 2 years with anonymous counts that need only 90 days, and every query on the audit log would have to skip them.
- **Prometheus and Grafana now.** Rejected for the local stack, as in ADR 0014: two or three more services before there is real traffic. Prometheus stores numbers, not runs, so it couldn't replace parts 1–3 anyway.
- **The Collector's spanmetrics connector** (metrics from spans, no code). Rejected for now: alpha, default buckets stop at 15 s while our runs take 6–90 s, and it turns span attributes into labels, which is how a requester label would sneak in ([spanmetrics README](https://github.com/open-telemetry/opentelemetry-collector-contrib/blob/main/connector/spanmetricsconnector/README.md)). Can be revisited in production with an explicit dimension list.
- **Computing production numbers from traces.** Rejected: traces are sampled and expire, and we'd need to scan a trace store for every number.

## Consequences

- **Metric labels and `run_metrics` columns never carry a requester, a channel name or text.** ADR 0014 gives the reason: thousands of label values, and personal data outside the audit rules. Labels come from a fixed list: `coworker`, `outcome`, `source`, `template`.
- **OpenTelemetry names follow the GenAI conventions** in their new repository (`semantic-conventions-genai`), which are still in Development status. Token usage is `gen_ai.client.inference.usage.*`, and `gen_ai.client.operation.duration` is not used for agent, tool or model calls. A rename upstream means a rename here.
- **The eval report grows** (`x_agent` gets context, turn-limit and timing fields), so the viewer and graders can use them without reading traces.
- **The auditor gets a second table and a second page.** Its retention job drops `run_metrics` rows after 90 days.
- **Production needs P6-01's metrics path** for alerts on live health. Until then, "is something wrong right now" is answered by the existing spike alert and by looking at the queue.

## Open questions

- Is 90 days enough to compare the platform before and after a model change? Sooner or later we may want monthly summaries kept longer.
- Should a coworker's owner see their own coworker's numbers, or only platform admins (ADR 0004)?
