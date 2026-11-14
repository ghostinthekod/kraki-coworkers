# P3-05: Audit log and refused-attempt alerts

**Phase:** 3, Mattermost integration · **Status:** todo · **Depends on:** [P3-03](P3-03-replies-and-smoke.md)
**References:** ADR 0013, ADR 0001, ADR 0006, ADR 0008, ADR 0009, [audit-log.md](../research/audit-log.md)

## Goal

Every token, tool call, refusal and guard verdict is stored as an audit event in an append-only Postgres table, delivered through the NATS stream `AUDIT`. Admins can query it, and repeated refused attempts raise an alert in a private platform-admin channel. Today the facts are only stdout lines, and `token_refused` has no requester.

## Tasks

- [ ] `crates/core` `audit` module: the `AuditEvent` type (fields as in ADR 0013), the subject names and one `publish` helper that waits for the JetStream ack. A unit test checks that no field can hold question text, tool results or free-text arguments.
- [ ] `cargo xtask nats-setup`: stream `AUDIT` (`limits` retention, `max_age` 7 days, `discard: new`, `deny_delete`, `deny_purge`, duplicate window 2 h).
- [ ] Postgres: database `coworker_audit`; roles `audit_owner`, `audit_writer` (insert only) and `audit_reader` (select only); table `audit.event` partitioned by month; triggers rejecting `UPDATE`, `DELETE` and `TRUNCATE`. Created by the init scripts in Compose.
- [ ] New `auditor` binary (one active instance, with a lease in NATS KV like the connector):
  - a durable consumer on `AUDIT` that inserts each event (`ON CONFLICT DO NOTHING`), then acknowledges it;
  - a monthly job that creates next month's partition and drops partitions older than 24 months.
- [ ] Token service: `token_issued` and `token_refused` as audit events, with requester, coworker, post id and job id. `requester: null` only when the post can't be read.
- [ ] Gateway: a `tool_call` event per call, published **before** the call is made or refused. If the publish isn't confirmed, return "unavailable" (fail closed; the worker retries later). Free-text arguments are replaced by their length and the ids of the resources returned.
- [ ] Agent: a `guard_verdict` event for every verdict that isn't "allow" (stage, rule, detector, action, score; never the flagged text), and intake refusals (G1).
- [ ] Connector: `intake_dropped` for events from off-limits channels, and bot removals from them.
- [ ] Alerts in the auditor, posted through `REPLIES` to a private platform-admin channel, each recorded as `alert_sent`:
  - **repeat:** one requester with 3 or more off-limits refusals, or injection flags in their own questions, within 24 h; at most one alert per person per 24 h;
  - **spike:** refusals or guard blocks across all coworkers in 15 minutes above a fixed threshold and above 5 times the 7-day average for that window.

  Injection found in a tool result counts only towards the spike rule and names the source.
- [ ] `cargo xtask audit` with `--requester`, `--coworker`, `--event` and `--since`, reading as `audit_reader`.
- [ ] Tests:
  - smoke: 3 off-limits requests as one user give exactly one alert in the admin channel;
  - with `AUDIT` unavailable, a tool call is refused and the job is retried later, not lost;
  - `UPDATE` and `DELETE` on `audit.event` as `audit_writer` fail.
- [ ] Later, with P4: `config_changed` events for the off-limits list and coworker configs.

## Done when

- One Mattermost question gives `token_issued`, its `tool_call` events and any `guard_verdict` events in `audit.event`, all with the same run id and trace id.
- `cargo xtask audit --requester lee.kowalski --since 1d` lists them.
- No audit row holds question text, tool results or free-text arguments.
- The repeat-alert smoke case passes, and cases A–F and the smoke suite still pass.
- The time each tool call spends on the audit publish is measured and noted here.
