---
status: proposed
---

# Progress while a coworker works: fixed step labels on core NATS

A run takes 10–20 s, and most of that is tool calls, not the model writing: in the "who owns api-gateway?" test the final answer took about 4 s of about 12 s. Until now the asker saw only ⏳ for the whole wait. People should see what the coworker is doing ("Checking Redmine tickets…"), without weakening the guardrails (ADR 0008), the single writer to Mattermost (ADR 0009) or the rule that replies don't name internal tools.

We decided: **the worker publishes one step per tool call, with a fixed label per tool, on core NATS (`progress.<coworker>`).** The connector (P3.2-02) turns steps into one progress post per thread; the app (P3.2-03) shows the label in its thinking bubble.

## How it works

- **A step** is `job_id`, `coworker`, `label`, `seq` and `at_ms` (`coworker_core::progress::Step`). Nothing else.
- **Labels are fixed text per tool** (`progress::label`), e.g. `query_tickets` → "Checking Redmine tickets", `read_doc` → "Reading a wiki page". An unknown tool gets "Working on it". The label never contains the tool's name, its arguments, its result, the question or model text. A unit test checks that every tool the MCP servers advertise has a label.
- **When:** the agent loop reports a step before each tool call and "Writing the answer" when it starts the final turn. Several tool calls in one model turn give one step each, in order.
- **Ordering:** `seq` counts up within a job. The worker never publishes a step lower than the last one it sent; consumers drop a step whose `seq` is lower than one they've seen.
- **Fire and forget:** publishing never fails or slows the run. A lost step is harmless: the next one, or the answer, replaces it.
- **Evals send nothing:** the eval endpoint passes no progress sink, so eval results can't change.
- **Traces:** each step is also a `coworker.progress` event on the run span, with its label and seq.

## Considered options

- **A draft reply edited in place as the model writes.** Rejected for now: the text would be shown before the G5 checks (grounding, setup disclosure, tool names) have run, so a reply that G5 corrects or blocks would already have been seen. It's a separate, later decision.
- **Steps on JetStream.** Rejected: a step is useful only for seconds. Storing, acknowledging and replaying it adds load to the queue for no benefit, and a replayed step after the answer would be wrong.
- **The worker writes the progress post itself.** Rejected: it breaks ADR 0009 (the connector is the only writer to Mattermost, and the only holder of bot tokens), and workers would need Mattermost credentials.
- **A separate stream to clients (server-sent events or WebSocket).** Rejected: every client would need a new connection and authentication. A Mattermost post reaches the web, desktop and mobile apps and our Flutter app with no new back end.
- **The tool names themselves as labels.** Rejected: replies already avoid naming internal tools (G5), and "query_tickets" means nothing to most people.

## Consequences

- **Core NATS subjects have no access control locally.** Anyone on the connection could read `progress.>`, but a step carries only a fixed label and a job id, so nothing about the question or the systems leaks. Production NATS accounts let only workers publish to `progress.>`, and only the connector subscribe.
- **New tools need a label**, or they show "Working on it". The unit test catches a missing one.
- **Steps are cheap:** at most one per tool call plus one per run, a few hundred bytes each, never stored.
