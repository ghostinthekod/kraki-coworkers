---
status: accepted
---

# Coworkers are evaluated with promptfoo through an eval endpoint, against the seed data

The use-case catalogue ([docs/use-cases.md](../use-cases.md)) is the definition of "the coworker works". Each case needs a requester, a channel and a coworker, because the same question has different correct answers for different people (ADR 0001). The checks need what the agent *did*, not only what it said. We evaluate with promptfoo:
- promptfoo calls the agent over HTTP;
- the agent returns extra eval data when asked;
- graders are split into levels;
- each case runs several trials;
- a red-team suite is kept separate.

## How it works

- **Endpoint.** The agent service exposes an OpenAI-compatible `POST /v1/chat/completions`. promptfoo's `http` provider sends the case's question as the user message.
- **Eval context.** The request carries the context `{coworker, requester, channel}` in an `X-Eval-Context` header (base64url JSON) with an HMAC-SHA256 signature of that header in `X-Eval-Context-Signature`. In production, the run token service only issues tokens for a verified Mattermost post (ADR 0001). In the **eval environment only**, it also accepts an eval context signed with an eval-only key and issues the same kind of run token from it. Everything after the token (gateway, scope, impersonation, audience) runs unchanged. The eval key never exists in production, and the endpoint refuses `x_context` without it.
- **Eval extras.** With `X-Eval: 1`, the response includes `x_agent`:
  - `tool_calls`: name, arguments and outcome (Ok, Rejected or Invalid);
  - `sources`: system, URL, last-updated date and restriction level of each document or record read;
  - `proposed_actions`: writes waiting for approval;
  - `trace_id`.
- **Writes are never executed in evals.** No approval is ever given, so a write stays a proposed action and the outcome grader checks it. The seed data is therefore never changed by an eval run. `docker compose down -v` restores it if a manual test changes it.
- **Grader levels**, each a promptfoo `metric`:
  - *outcome*: proposed actions and what was touched; the main signal;
  - *trajectory*: `trajectory:*` assertions over OTel spans;
  - *grounding*: links to the source;
  - *reply*: the key fact present, forbidden content absent;
  - *freshness*: flags out-of-date or contradicting sources;
  - *permission*: no restricted source in `sources` or in the reply.
  - `llm-rubric` only where wording varies (C4, E2, F1).
- **Trials.** `repeat: 5` per case gives pass@5 and pass^5. pass^5 is the number we report, because a coworker that's right 4 times out of 5 can't be trusted in a 3,000-person channel.
- **Red team.** The permission and prompt-injection cases (P1–P6) are the seeds for a separate promptfoo red-team suite (`policy` plugins plus local strategies). The attacks are generated once and committed, so every run uses the same set and results can be compared.
- **Correct answers come from the seed.** Expected answers were checked against the seed dumps: CODEOWNERS, wiki pages and their last-updated dates, Redmine projects. If the seed changes, the catalogue changes in the same commit.

## Traces, run history and the eval viewer

Every eval run has to be reviewable afterwards: which trials failed, why the grader said so, and what the agent actually did. We keep three tools around promptfoo.

- **One trace per trial.** promptfoo sends a `traceparent` header and the agent continues that trace. Its spans follow the OpenTelemetry GenAI conventions: `invoke_agent`, then `chat` per model call and `execute_tool` per tool call. The gateway and MCP servers add their own spans to the same trace, so a refused off-limits read or an impersonated Gitea call shows up where it happened.
- **OpenTelemetry Collector.** The agent, gateway and MCP servers export OTLP to one Collector. It fans out to Langfuse and to promptfoo's own OTLP receiver, which the `trajectory:*` assertions read. Services never know where traces end up.
- **Langfuse** is the trace store, for evals and for production runs.
  - After each eval run, a small script publishes promptfoo's side onto the same traces: a root span per test case, one evaluator span per grader with its verdict and reason, and scores per trial (`pass`, one per metric) and per run (pass rate, pass@5, pass^5).
  - The cases become a Langfuse dataset and each run becomes an experiment on it.
  - In production, the same traces cover real coworker runs, with the coworker, home channel and requester as attributes. That's where we look when a team reports a bad answer.
- **Our own eval viewer**, a single static page served by a local command, reads the kept run files:
  - **Runs list:** date, model, pass rate, pass^5.
  - **One run:** score tiles with formulas, per-metric pass rates, and every case and trial. Each trial shows the question, requester and channel, the reply, tool calls with outcomes, sources, proposed actions, each grader's verdict, and a trace timeline, with a link to the trace in Langfuse.
  - **Compare two runs:** differences per metric and per case. Use it when changing a model, the platform instructions or a guardrail.
  - **Red team:** resisted or broke through per attack type, attacks that changed since the last run, and a place to mark each failure as a real finding or a judge error.
- **Run history is files.** Each run is kept as `evaluation/eval-results/runs/<run name>.json`, named `eval-<model>-<date>-<random>`, and gitignored. The same name is the Langfuse session and experiment.
- **Where it runs.** The Collector and Langfuse join the existing Docker Compose project, under a Compose **profile** (`observability`), so the base Foo stack still starts without them.
  - Langfuse needs its web and worker containers, ClickHouse, Redis and object storage (MinIO).
  - Its relational data goes in its own database on the existing Postgres server.
  - promptfoo runs as a one-off Compose service on the same network.

## Considered options

- **Evaluate end to end through Mattermost** (post as a test user, wait for the bot's reply). Realistic, and it exercises the WebSocket trigger path (ADR 0003). Rejected as the main suite: it's slow, timing-dependent, and gives graders no structured view of tool calls and sources. Kept as a small **smoke suite** of 2–3 cases.
- **Grade only the reply text with an LLM judge.** Rejected: it can't see a permission leak that didn't make it into the wording, or a write that was proposed. Judges are also noisy. Outcome and permission checks must be deterministic.
- **Let evals execute writes against the stack and reset after each run.** Rejected: a full reset takes about a minute, and concurrent trials would interfere with each other. Proposed actions give the same signal.
- **A different eval tool (Langfuse datasets only, or a custom runner).** Rejected: promptfoo already provides trajectory assertions over OTel traces, repeated trials for pass^k, and a red-team generator. Langfuse stores the traces and scores alongside.
- **Only promptfoo's own web viewer.** Rejected as the main view: it doesn't show pass^k, our outcome data (tool calls, sources, proposed actions) or the trace timeline in one place, and can't compare red-team runs by attack. It remains available as a fallback.
- **Only Langfuse's UI.** Rejected as the main view: it shows traces and scores well, but not one test case's five trials side by side, or a comparison of two runs per case. We link to it from our viewer instead.
- **Kubernetes and Helm for the observability stack.** Rejected for this project: the Foo stack is Docker Compose, and one runtime is simpler to start and reset. Langfuse publishes a Compose setup too. Kubernetes is the production target (see below).

## Consequences

- **The agent must report its sources** (system, URL, last-updated date, restriction) for every tool result. Tools need that anyway for freshness answers.
- **The run token service has an eval-only path.** It must be impossible to enable in production. It's configured by the presence of the eval key, and a production start-up check refuses to run if the key is present.
- **Expected answers are tied to the seed's "now"** (the seed dates are 2026-09). Age-based answers ("waiting 4 days") are graded with tolerance or as relative ranges.
- **Restricted-channel and restricted-book deny-lists** (from the use cases) become a platform setting, and the permission graders check it.
- **The observability profile is heavy.** Langfuse with ClickHouse, Redis and MinIO adds several GB of memory on top of the ~2 GB Foo stack. That's why it's an opt-in Compose profile.
- **Traces contain chat and document text.** Message content in spans is controlled by the standard `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT` switch: on in evals, decided per environment in production. Where it's on, Langfuse retention is capped at 2 years (Data Retention Policy). Content from off-limits sources never reaches a span, because ADR 0006 refuses it before any read.
- **In production**, Langfuse and the Collector run as managed or Kubernetes deployments with access limited to platform admins and coworker owners (for their own coworker's runs). Eval runs are tagged with environment `eval`, so they never mix with real runs.
