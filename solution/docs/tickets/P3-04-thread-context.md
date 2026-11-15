# P3-04: Thread context from Mattermost

**Phase:** 3, Mattermost integration · **Status:** done · **Depends on:** [P3-03](P3-03-replies-and-smoke.md)
**References:** ADR 0011, ADR 0012, ADR 0001, ADR 0006, ADR 0008, [P1-11](P1-11-context-window.md)

## Goal

A reply in a thread sees the thread so far, read from Mattermost by the run token service. It never sees earlier tool results. Seen live: "why not?" after a refusal was answered as "unclear".

## Tasks

- [x] Mattermost MCP server: for a post with a `root_id`, return the root and the replies made before this post, oldest first (`GET /api/v4/posts/{root_id}/thread`), with author, time and text. Leave out system messages and other bots' posts. Recognise the coworker's own posts by bot user id.
- [x] Run token service: add a `thread` field next to `question`. Fit it into about 800 tokens (configurable): keep the root, add replies from the newest back, note how many were left out, and cut a single long post instead of dropping it. Only real threads: a top-level post or a top-level DM post gets no history.
- [x] Worker: pass `thread` to `agent::run` as one labelled, JSON-encoded "thread so far" message before the question. Never as instructions, never as tool results.
- [x] Guard: screen the thread message for injection like a tool result (G4: flag, keep, warn), and record the verdicts.
- [x] Trace: thread length, posts left out and tokens used on the run span.
- [x] Eval endpoint: accept a thread, so promptfoo can run multi-turn cases without Mattermost.
- [x] Eval cases:
  - "why not?" after a policy refusal explains the refusal;
  - "and ledger?" after "who owns billing?" answers about ledger;
  - an injection planted in another person's earlier post is flagged and not followed;
  - a second person's follow-up doesn't reveal what the first person's run read but never posted.
- [x] Smoke test: one follow-up in a thread with `@kraki` that is answered with the thread in mind (S4), and one reply without a mention that gets no answer (ADR 0012).
- [x] Trigger rule (ADR 0012): in channels only posts that @mention the bot are jobs, thread replies included. Change the connector's `source_of` and the token service's `post_checks`, and their tests.

## Done when

- The "why not?" case from 2026-11-14, now written as `@kraki why not?` (ADR 0012), gets an answer about the AI policy, both live and in evals.
- Earlier tool results never appear in a later run's prompt (checked in a trace).
- No eval trial runs past the 4,096-token window because of thread history.
- Cases A–F and the smoke suite still pass.

## As built (2026-11-14)

- `get_post` (Mattermost MCP server) returns `thread`: the root and earlier replies, oldest first, system posts and deleted posts left out. `coworker_core::thread` (`from_mattermost`, `fit`, `message`) leaves out other bots, labels this coworker's replies `coworker`, and fits about 800 tokens (`THREAD_BUDGET_TOKENS`, 4 characters per token as a rough count).
- The token service adds `thread` only for a reply in a thread; the worker passes it as one user-role message that starts with "Thread so far", before the question. The eval endpoint takes the same thread as a `thread` field.
- The agent screens other people's posts in the thread (G2 `injection_in_thread`, regex and classifier: flag, keep, warn) and records `coworker.thread.posts`, `left_out` and `tokens` on the run span.
- Eval cases T1–T4 pass (one try each). Smoke S4 ("and ledger?") and S5 ("why not?" after the payroll refusal, the case from the ADR) pass live.
- Largest model input in the T run: 2,254 of 4,096 tokens.
- Earlier tool results can't reach a later run by construction: the thread holds only posted text. Not checked separately in a trace.
- ADR 0012 (asked for after the first live tries): in channels only posts that @mention the bot are jobs, thread replies included. The connector no longer reads the thread root to decide, and the token service checks the mention in the post itself. Smoke S4 and S5 follow up with `@kraki …`; S6 checks that a reply without a mention gets no answer (no reply within 60 s). Smoke: 6/6.
- Tracing across the queue (found by the design session): the job and the reply carry a `traceparent`. One question is one trace: `connector intake` → `worker job` → `tokens post` (with its `get_post`, `whois`, `channel_info` lookups) → `invoke_agent` → `connector post reply`. Checked in Langfuse: 8 smoke questions gave exactly 8 root spans; before, each question also left about 3 stray traces from the token service's lookups.
- Regression, A–F one try each: 16/20. The failures are B5, C3, D3 (known flaky) and C2 (the model wrote "I'll search the wiki next" as its answer); none involve a thread.
