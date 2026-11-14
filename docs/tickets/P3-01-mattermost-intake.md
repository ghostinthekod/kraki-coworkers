# P3-01: Mattermost connector: bots, WebSocket intake and trigger filter

**Phase:** 3, Mattermost integration · **Status:** todo · **Depends on:** [P1-10](P1-10-first-coworkers-and-cases.md)
**References:** ADR 0003, ADR 0006, ADR 0009

## Goal

A separate connector service hears mentions, DMs and thread replies for each coworker bot and turns them into jobs.

## Tasks

- [ ] New `crates/connector` and Compose service `connector`; NATS 2.11 in Compose; `cargo xtask nats-setup` creates the `RUNS` and `REPLIES` streams, the `workers` consumer and the KV buckets (ADR 0009).
- [ ] Admin settings; bot account and token by script. Bot tokens only in the connector.
- [ ] One WebSocket per bot. Only one active connector: a lease key with a TTL in KV bucket `connector`, refreshed every 5 s; the standby takes over when it expires.
- [ ] Filter: skip bots and system posts, off-limits channels; keep mentions, DMs and replies in its threads.
- [ ] Publish the job to `runs.<coworker>.<source>` with `Nats-Msg-Id: <post>:<coworker>`; write `queued` to `job-status`; add a ⏳ reaction.
- [ ] Catch-up after a reconnect or restart from the cursor in KV; move the cursor only after JetStream confirms the publish.

## Done when

- A mention in the home channel creates exactly one job, also when the same event arrives twice.
- Stop the connector, post three mentions, start it again: all three jobs appear, once each.
- Kill the active connector: the standby takes over within 20 s.
