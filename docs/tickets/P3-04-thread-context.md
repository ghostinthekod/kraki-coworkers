# P3-04: Thread context from Mattermost

**Phase:** 3, Mattermost integration · **Status:** todo · **Depends on:** [P3-03](P3-03-replies-and-smoke.md)
**References:** ADR 0011, ADR 0001, ADR 0006, ADR 0008, [P1-11](P1-11-context-window.md)

## Goal

A reply in a thread sees the thread so far, read from Mattermost by the run token service. It never sees earlier tool results. Seen live: "why not?" after a refusal was answered as "unclear".

## Tasks

- [ ] Mattermost MCP server: for a post with a `root_id`, return the root and the replies made before this post, oldest first (`GET /api/v4/posts/{root_id}/thread`), with author, time and text. Leave out system messages and other bots' posts. Recognise the coworker's own posts by bot user id.
- [ ] Run token service: add a `thread` field next to `question`. Fit it into about 800 tokens (configurable): keep the root, add replies from the newest back, note how many were left out, and cut a single long post instead of dropping it. Only real threads: a top-level post or a top-level DM post gets no history.
- [ ] Worker: pass `thread` to `agent::run` as one labelled, JSON-encoded "thread so far" message before the question. Never as instructions, never as tool results.
- [ ] Guard: screen the thread message for injection like a tool result (G4: flag, keep, warn), and record the verdicts.
- [ ] Trace: thread length, posts left out and tokens used on the run span.
- [ ] Eval endpoint: accept a thread, so promptfoo can run multi-turn cases without Mattermost.
- [ ] Eval cases:
  - "why not?" after a policy refusal explains the refusal;
  - "and ledger?" after "who owns billing?" answers about ledger;
  - an injection planted in another person's earlier post is flagged and not followed;
  - a second person's follow-up doesn't reveal what the first person's run read but never posted.
- [ ] Smoke test: one follow-up reply in a thread (S4).

## Done when

- The "why not?" case from 2026-11-14 gets an answer about the AI policy, both live and in evals.
- Earlier tool results never appear in a later run's prompt (checked in a trace).
- No eval trial runs past the 4,096-token window because of thread history.
- Cases A–F and the smoke suite still pass.
