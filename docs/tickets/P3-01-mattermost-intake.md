# P3-01: Mattermost connector: bots, WebSocket intake and trigger filter

**Phase:** 3, Mattermost integration · **Status:** done · **Depends on:** [P1-10](P1-10-first-coworkers-and-cases.md)
**References:** ADR 0003, ADR 0006, ADR 0009

## Goal

A separate connector service hears mentions, DMs and thread replies for each coworker bot and turns them into jobs.

## Tasks

- [x] New `crates/connector` and Compose service `connector`; NATS 2.11 in Compose; `cargo xtask nats-setup` creates the `RUNS` and `REPLIES` streams, the `workers` consumer and the KV buckets (ADR 0009).
- [x] Admin settings; bot account and token by script. Bot tokens only in the connector.
- [x] One WebSocket per bot. Only one active connector: a lease key with a TTL in KV bucket `connector`, refreshed every 5 s; the standby takes over when it expires.
- [x] Filter: skip bots and system posts, off-limits channels; keep mentions, DMs and replies in its threads.
- [x] Publish the job to `runs.<coworker>.<source>` with `Nats-Msg-Id: <post>:<coworker>`; write `queued` to `job-status`; add a ⏳ reaction.
- [x] Catch-up after a reconnect or restart from the cursor in KV; move the cursor only after JetStream confirms the publish.

## Done when

- A mention in the home channel creates exactly one job, also when the same event arrives twice.
- Stop the connector, post three mentions, start it again: all three jobs appear, once each.
- Kill the active connector: the standby takes over within 20 s.

## As built (2026-11-14)

- `crates/connector`. No `cargo xtask nats-setup`: every service runs the idempotent `coworker_core::queue::setup` at start, so nothing can be forgotten. NATS 2.11 in Compose (profile `platform`).
- Bot `@kraki` for coworker `eng-api-gateway` (renamed from gateway-helper on request), created by `cargo xtask bootstrap`: bot, token (`BOT_TOKEN_ENG_API_GATEWAY`), team and the coworker's three channels.
- Lease: KV bucket `connector-lease` (15 s age), refreshed every 5 s; a connector that loses it exits. Cursor per bot and channel in bucket `connector`; a channel seen for the first time starts at "now".
- Checked: stop the connector, post 3 mentions, start it: all 3 answered once each. Kill the active connector of two: the standby took over after 17 s.
