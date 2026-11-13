# P3-02: Job queue and run token from the verified post

**Phase:** 3, Mattermost integration · **Status:** todo · **Depends on:** [P3-01](P3-01-mattermost-intake.md), [P1-02](P1-02-run-token-service.md)
**References:** ADR 0001, ADR 0003

## Goal

Durable jobs and the production token path.

## Tasks

- [ ] Postgres queue keyed on post + coworker.
- [ ] Token service re-fetches the post and checks author and channel.

## Done when

- Retries never run a job twice; a forged post ID is refused.
