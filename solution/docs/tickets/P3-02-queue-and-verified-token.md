# P3-02: Agent workers and the run token from the verified post

**Phase:** 3, Mattermost integration · **Status:** done · **Depends on:** [P3-01](P3-01-mattermost-intake.md), [P1-02](P1-02-run-token-service.md)
**References:** ADR 0001, ADR 0003, ADR 0009

## Goal

Stateless agent workers take jobs from NATS JetStream, and the run token comes from the post Mattermost holds, not from the agent.

## Tasks

- [x] Worker loop in `crates/agent` on the durable pull consumer `workers`; shared job, reply and status types in `crates/core`.
- [x] Keep-alive while running (`AckKind::Progress` every 30 s); jobs older than 24 h are expired with a "please ask again" reply.
- [x] Failure handling: *unavailable* (gateway, token service or model down) gives the job back with a delay and opens a circuit breaker that stops fetching, without counting a failure; *refused* posts the refusal and drops the job; *failed* retries up to 3 times, counted in `job-status`.
- [ ] Per-coworker limit on parallel runs, read from `job-status`.
- [x] Token service re-fetches the post and takes the author and channel from Mattermost.
- [x] Token service rules: posts up to 24 h old; the first token creates `post-tokens/<post>.<coworker>` (atomic create); later tokens only for the same job while it is not done, at most 3.

## Done when

- Two workers never run the same job; kill a worker mid-run and another finishes the job.
- Stop the gateway for 10 minutes, post a mention, start the gateway: the answer arrives once, with no failure counted.
- A forged post ID is refused; a token for a finished job is refused (409).
- `docker compose up --scale agent-worker=3` spreads jobs over all three.

## As built (2026-11-14)

- Worker = the agent image with `ROLE=worker` (`crates/agent/src/entry/worker/`; since the 2026-11-15 restructure), Compose service `agent-worker`.
- Token service production path: the worker sends `{post_id, coworker, job_id}` with `WORKER_SECRET` (interim until Keycloak, P4-03). The gateway reads the post through the Mattermost MCP server's new gateway-only tool `get_post`; checks: not a bot or system post, addressed to the bot (mention, DM, its thread), channel allowed and not off limits, at most 24 h old; then the `post-tokens` record. The question text also comes from the post, not from the job.
- Not done: the per-coworker limit on parallel runs (one worker pool limit only, `WORKER_PARALLEL_RUNS`).
- Checked: gateway stopped 90 s (not 10 min) while a mention waited: answered once after restart, retried as "unavailable", never counted as a failure. A worker killed mid-run: the job came back after 60 s to the other worker (delivered=2) and was answered once. Forged post id: 404. Token for an answered job: 409. Same post, other job id: 409. Wrong worker secret: 401.
