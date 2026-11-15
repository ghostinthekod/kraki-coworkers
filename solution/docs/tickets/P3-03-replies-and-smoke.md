# P3-03: Thread replies through the outbox and smoke suite

**Phase:** 3, Mattermost integration · **Status:** done · **Depends on:** [P3-02](P3-02-queue-and-verified-token.md)
**References:** ADR 0005, ADR 0009

## Goal

Answers in the thread, posted by the connector from the `REPLIES` stream, and tested through real chat.

## Tasks

- [x] Workers publish the rendered reply to `replies.<coworker>` with the job id as message id, then acknowledge the job.
- [x] Connector posts the reply in the thread, swaps ⏳ for ✅, acknowledges the reply message; retries while Mattermost is down.
- [x] "I'm delayed" note, posted once, when a job is still `queued` after 3 minutes.
- [x] 2–3 smoke cases posted as real users.

## Done when

- Same answer as the eval endpoint for B1; smoke suite passes.
- Stop the connector after a worker finished: the reply is posted once when it starts again.

## As built (2026-11-14)

- Replies: `REPLIES` stream, posted by the connector; `replied` in job-status stops a redelivered reply from being posted twice; ⏳ swapped for ✅.
- "I'm delayed" note: built, not yet seen in a test (needs a job queued over 3 minutes).
- `cargo xtask smoke`: S1 ownership in a channel (as B1), S2 off-limits channel named (as P2), S3 direct message (as B3), posted as lee.kowalski. 3/3 pass; answers in 7–17 s, ⏳ after about 5 s.
- Known gap: a reply in a thread only sees that one post, not the thread so far (seen live: "why not?" after a refusal). Designed separately (proposed ADR 0011).
