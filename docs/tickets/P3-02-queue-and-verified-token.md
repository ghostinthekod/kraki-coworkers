# P3-02: Agent workers and the run token from the verified post

**Phase:** 3, Mattermost integration · **Status:** todo · **Depends on:** [P3-01](P3-01-mattermost-intake.md), [P1-02](P1-02-run-token-service.md)
**References:** ADR 0001, ADR 0003, ADR 0009

## Goal

Stateless agent workers take jobs from NATS JetStream, and the run token comes from the post Mattermost holds, not from the agent.

## Tasks

- [ ] Worker loop in `crates/agent` on the durable pull consumer `workers`; shared job, reply and status types in `crates/core`.
- [ ] Keep-alive while running (`AckKind::Progress` every 30 s); jobs older than 24 h are expired with a "please ask again" reply.
- [ ] Failure handling: *unavailable* (gateway, token service or model down) gives the job back with a delay and opens a circuit breaker that stops fetching, without counting a failure; *refused* posts the refusal and drops the job; *failed* retries up to 3 times, counted in `job-status`.
- [ ] Per-coworker limit on parallel runs, read from `job-status`.
- [ ] Token service re-fetches the post and takes the author and channel from Mattermost.
- [ ] Token service rules: posts up to 24 h old; the first token creates `post-tokens/<post>.<coworker>` (atomic create); later tokens only for the same job while it is not done, at most 3.

## Done when

- Two workers never run the same job; kill a worker mid-run and another finishes the job.
- Stop the gateway for 10 minutes, post a mention, start the gateway: the answer arrives once, with no failure counted.
- A forged post ID is refused; a token for a finished job is refused (409).
- `docker compose up --scale agent-worker=3` spreads jobs over all three.
