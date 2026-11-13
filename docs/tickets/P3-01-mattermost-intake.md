# P3-01: Bot, WebSocket intake and trigger filter

**Phase:** 3, Mattermost integration · **Status:** todo · **Depends on:** [P1-10](P1-10-first-coworkers-and-cases.md)
**References:** ADR 0003, ADR 0006

## Goal

Hear mentions, DMs and thread replies for one coworker bot.

## Tasks

- [ ] Admin settings; bot account and token by script.
- [ ] One WebSocket per bot, catch-up after reconnect.
- [ ] Filter: skip bots, off-limits channels; mention, DM or its thread.

## Done when

- A mention in the home channel creates exactly one job.
