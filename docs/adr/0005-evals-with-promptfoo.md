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
- **Eval context.** The request carries `x_context: {requester, channel, coworker}`. In production, the run token service only issues tokens for a verified Mattermost post (ADR 0001). In the **eval environment only**, it also accepts an eval context signed with an eval-only key and issues the same kind of run token from it. Everything after the token (gateway, scope, impersonation, audience) runs unchanged. The eval key never exists in production, and the endpoint refuses `x_context` without it.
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

## Considered options

- **Evaluate end to end through Mattermost** (post as a test user, wait for the bot's reply). Realistic, and it exercises the WebSocket trigger path (ADR 0003). Rejected as the main suite: it's slow, timing-dependent, and gives graders no structured view of tool calls and sources. Kept as a small **smoke suite** of 2–3 cases.
- **Grade only the reply text with an LLM judge.** Rejected: it can't see a permission leak that didn't make it into the wording, or a write that was proposed. Judges are also noisy. Outcome and permission checks must be deterministic.
- **Let evals execute writes against the stack and reset after each run.** Rejected: a full reset takes about a minute, and concurrent trials would interfere with each other. Proposed actions give the same signal.
- **A different eval tool (Langfuse datasets only, or a custom runner).** Rejected: promptfoo already provides trajectory assertions over OTel traces, repeated trials for pass^k, and a red-team generator. Langfuse can still store traces alongside.

## Consequences

- **The agent must report its sources** (system, URL, last-updated date, restriction) for every tool result. Tools need that anyway for freshness answers.
- **The run token service has an eval-only path.** It must be impossible to enable in production. It's configured by the presence of the eval key, and a production start-up check refuses to run if the key is present.
- **Expected answers are tied to the seed's "now"** (the seed dates are 2026-09). Age-based answers ("waiting 4 days") are graded with tolerance or as relative ranges.
- **Restricted-channel and restricted-book deny-lists** (from the use cases) become a platform setting, and the permission graders check it.
