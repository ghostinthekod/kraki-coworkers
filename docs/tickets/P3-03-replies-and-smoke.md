# P3-03: Thread replies through the outbox and smoke suite

**Phase:** 3, Mattermost integration · **Status:** todo · **Depends on:** [P3-02](P3-02-queue-and-verified-token.md)
**References:** ADR 0005, ADR 0009

## Goal

Answers in the thread, posted by the connector from the `REPLIES` stream, and tested through real chat.

## Tasks

- [ ] Workers publish the rendered reply to `replies.<coworker>` with the job id as message id, then acknowledge the job.
- [ ] Connector posts the reply in the thread, swaps ⏳ for ✅, acknowledges the reply message; retries while Mattermost is down.
- [ ] "I'm delayed" note, posted once, when a job is still `queued` after 3 minutes.
- [ ] 2–3 smoke cases posted as real users.

## Done when

- Same answer as the eval endpoint for B1; smoke suite passes.
- Stop the connector after a worker finished: the reply is posted once when it starts again.
