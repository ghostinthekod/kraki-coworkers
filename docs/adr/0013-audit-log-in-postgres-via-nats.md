---
status: accepted
---

# The audit log is an append-only Postgres table, fed through a NATS stream, with alerts for refused attempts

ADR 0001, 0006 and 0008 promise an audit log: who asked which coworker to do what, what was refused and why, kept 2 years at most. ADR 0006 adds that repeated refused attempts are reported to platform admins. Today we only write JSON lines to the containers' stdout:
- the gateway's `tool_call`;
- the token service's `token_issued` and `token_refused`, which has no requester.

Guard verdicts appear only in traces. Nothing stores the lines, nothing can be searched, and nothing alerts.

We decided:

1. **The record is a Postgres table** that the services can only add to, in the Postgres 16 we already run.
2. **Events get there through a NATS JetStream stream `AUDIT`.** A small new `auditor` service writes them to Postgres and runs the alert rules.
3. **The gateway fails closed.** If an audit event can't be stored, the tool call isn't made.
4. **Audit events never hold content**, only who, what, which resource, the outcome and the reason.

Research, with sources: [audit-log.md](../research/audit-log.md).

> **As built (phase 3.1, 2026-11-14):** as described, with these differences. The event id is a UUID v7 rather than a ULID (also time-ordered). The gateway writes a second event, `tool_result`, after each call, with the outcome and the source ids. The stream is created by the services' shared NATS setup. Alerts are posted by a dedicated bot, @kraki-alerts, in the private channel ~platform-alerts. See docs/tickets/P3.1-01.

## How it works

```
gateway / token service / agent / connector ──publish, wait for ack──▶ stream AUDIT ──▶ auditor ──INSERT──▶ Postgres audit.event
                                                                                           │
                                                                                           └─ alert rules ──▶ REPLIES ──▶ connector ──▶ platform-admin channel
```

### The event

One type in `crates/core` (`audit` module), used by every service:

| Field | Example |
|---|---|
| `event_id` (ULID, also the NATS message id) | `01JD…` |
| `ts`, `service`, `event` | `token_refused`, `tool_call`, `guard_verdict`, `intake_dropped`, `config_changed`, `alert_sent` |
| `run_id`, `trace_id`, `post_id`, `job_id` | links to the run and its trace in Langfuse |
| `requester`, `coworker`, `config_version`, `audience` | `lee.kowalski`, `eng-api-gateway`, `7`, `eng-all` |
| `tool_or_rule` | `search_docs`, `off_limits`, `g2 injection_in_question` |
| `resource_system`, `resource_id` | `mattermost`, the channel's id |
| `outcome`, `reason` | `refused`, `off_limits: payroll` |
| `detail` (JSON) | `stage`, `detector`, `score`; never text |

**No content:** no question text, no tool results and no free-text tool arguments. A search keeps the tool, the query's length and the ids of the resources it returned. The flagged text of a guard verdict is never stored (ADR 0008). This changes today's `tool_call` line, which logs the full arguments.

### Stream `AUDIT`

| Setting | Value | Why |
|---|---|---|
| `retention` | `limits` | Messages stay until they expire, unlike `RUNS` and `REPLIES`, which delete a message once it's handled |
| `max_age` | 7 days | A buffer, not the store: covers a Postgres outage |
| `deny_delete`, `deny_purge` | `true` | Events can't be removed one by one or purged. These can't be turned off later |
| `discard` | `new` | A full stream refuses new events, and the gateway then fails closed, instead of dropping old events |
| `duplicate_window` | 2 h | The message id is the event id, so a retry isn't stored twice |

### Postgres

- A separate database, `coworker_audit`, with table `audit.event` partitioned by month.
- **Three roles:**

  | Role | Can |
  |---|---|
  | `audit_owner` | Owns the table. Only used by migrations and the monthly partition job |
  | `audit_writer` | `INSERT` only. Used by the auditor |
  | `audit_reader` | `SELECT` only. Used by admins' queries |

- **Triggers reject** `UPDATE`, `DELETE` and `TRUNCATE`.
- **Retention:** the auditor creates next month's partition and drops partitions older than 24 months. Dropping a whole partition is the only way rows are removed.

### Who writes what

| Service | Events |
|---|---|
| Token service | `token_issued`, `token_refused`, now with requester, coworker, post id and job id |
| Gateway | `tool_call` per call, allowed or refused, published **before** the call is made or refused. If the publish isn't confirmed, the call returns "unavailable", which the worker already retries later (ADR 0009). The job isn't lost |
| Agent | `guard_verdict` for every verdict that isn't "allow" (flag, block, redact), and intake refusals (G1) |
| Connector | `intake_dropped` for events from off-limits channels, and bot removals from them (ADR 0006, layers 2 and 3) |
| Setup / config | `config_changed` for the off-limits list and coworker configs (ADR 0006, 0007) |

The stdout lines stay for debugging, and the same facts stay on the trace spans for investigating in Langfuse. Neither of them is the record.

### Alerts

The auditor checks the rules after each insert and once a minute:

- **Repeat:** one requester has 3 or more off-limits refusals, or flagged injection attempts in their own questions, within 24 h. At most one alert per person per 24 h.
- **Spike:** refusals or guard blocks across all coworkers in the last 15 minutes go above a fixed threshold and above 5 times the 7-day average for that time window.

Alerts are posted through `REPLIES` to a **private platform-admin channel**, so only the connector holds bot tokens (ADR 0009). The alert names the person, rule, coworker and counts, with the SQL to see the events. It never includes the question. The alert itself is recorded as `alert_sent`.

Injection found in a wiki page, ticket or repo is **not** charged to the person who asked. It counts towards the spike rule and names the source, so the page's owner can fix it.

### Querying

For v1, admins use read-only SQL as `audit_reader`: a few saved queries and `cargo xtask audit` (e.g. `--requester lee.kowalski --since 30d`). A page in the console is for later (ADR 0004).

## Considered options

- **Loki with Alloy and Grafana.** Good search and built-in per-person alert rules with LogQL. Not chosen:
  - three more services on an already full machine;
  - AGPL-3.0;
  - no login of its own;
  - lines read from Docker stdout can be lost;
  - logs can be removed through the delete API.

  Possible later as a second copy for full-text search next to traces.
- **Langfuse as the store.** We already run it, and it has threshold alerts. Rejected:
  - traces hold content (tool inputs and outputs);
  - traces can be deleted in the UI and API;
  - data retention on self-hosted needs the Enterprise licence;
  - spans are sent in the background and can be dropped.

  It stays the place to investigate a run.
- **A NATS stream as the only store** (`max_age` 2 years). Append-only out of the box, but it can only be read by time and subject: "lee's refusals last month" or a count per person would need our own index anyway.
- **Postgres written directly by every service.** Simpler, but a Postgres outage would stop every tool call, and every service would need database credentials. The stream lets the auditor be the only writer and covers short outages.
- **stdout or OpenTelemetry logs as the record.** Lossy by design (in-memory queues, log rotation). OpenTelemetry logs can be a second copy later.
- **Failing open** (log in the background, never block a call). Rejected: a tool call with no audit record is exactly what an audit must not miss. The cost is one JetStream round trip per tool call, a few milliseconds locally (not measured yet).

## Consequences

- **One new service, `auditor`** (Rust, one instance with a lease like the connector). The rest is a database, three roles and migrations. Everything is under open licences (PostgreSQL, Apache-2.0).
- **Tool calls depend on NATS.** They already do for jobs, so no new failure mode, but one more round trip per call.
- **Not tamper-proof against admins.** The table owner and Postgres superusers can still disable triggers or drop the table. NATS stream deletion must be blocked by permissions. Production steps:
  - the owner role held by a separate security admin;
  - pgAudit on the audit database;
  - a monthly digest of each closed partition, kept outside Postgres;
  - JetStream API permissions that block deleting or updating `AUDIT`.
- **Naming a person in an alert is a disclosure.** It goes only to the private platform-admin channel, as ADR 0006 intends. Most refusals are honest questions, which is why the threshold is 3 in 24 h, not 1.
- **The `tool_call` line changes.** Free-text arguments are no longer logged, so explaining a refusal relies on the trace, which keeps the input for the trace's own retention.
- **Evals and smoke:**
  - unit tests for the event schema and the "no content" rule;
  - a smoke case that makes 3 off-limits requests as one user and expects one alert in the admin channel;
  - a test that the gateway refuses a tool call when `AUDIT` can't be written.

## Open questions

- **Exact retention:** drop at 24 complete months, or earlier? Legal to confirm against the AI policy.
- **Pseudonymised requesters:** do Foo's rules require pseudonymising requesters after some months? Partition drops alone wouldn't cover that.
- **NATS permissions:** the exact JetStream API permission subjects that block deleting `AUDIT` still need confirming in the NATS docs.
