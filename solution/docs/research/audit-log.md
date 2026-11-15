# Research: the audit log

Researched 2026-11-14 against vendor docs, specs and source code, plus this repo's ADRs and code. Anything not stated by a source is marked **[inference]**. Where a source didn't confirm a fact, the note says so.

## 1. Question and short answer

**Question:** what is the best way to build the audit log that ADR 0001, ADR 0006 and ADR 0008 promise: who asked which coworker to do what, what was refused and why, kept 2 years at most, queryable by admins, with alerts?

**Short answer:**

- **Store audit events in Postgres** (already running), in a monthly-partitioned table that the writer can only `INSERT` into. Retention is `DROP` of partitions older than 24 months.
- **Carry them there over NATS JetStream** (already running): services publish to an `AUDIT` stream with `deny_delete` and `deny_purge`, and a small `auditor` service writes them to Postgres and runs the alert rules.
- **The gateway fails closed:** if the audit event can't be stored in JetStream, the tool call isn't made.
- **Not Loki** (three new services, AGPL, no built-in auth), **not Langfuse** (retention is Enterprise on self-hosted, and traces hold content), **not stdout or OTel logs as the record** (lossy by design). OTel logs can be a second copy later.

## 2. Requirements

| # | Requirement | Source |
|---|---|---|
| R1 | **Who did what:** requester, coworker, tool or rule, resource, outcome, reason, run id, time. Never content. | ADR 0001, 0006, 0008 |
| R2 | **Kept 2 years at most**, then deleted. | Foo's AI policy, ADR 0008 |
| R3 | **Append-only**, tamper-resistant enough for an internal audit. | ADR 0001 |
| R4 | **Queryable by admins**, e.g. "show lee's refusals last month". | ADR 0006 |
| R5 | **Alerts** to a platform-admin Mattermost channel: spikes, and one person repeating refused attempts (e.g. 3 off-limits refusals in 24 h). | ADR 0006 |
| R6 | **Small footprint:** one dev machine; the 16 GB GPU box is already busy. | project constraint |
| R7 | **Open licences** preferred; note AGPL. | ADR 0008 (models), project practice |
| R8 | **Rust services** write the events. | repo |
| R9 | **No silent loss:** a refused or allowed access isn't lost because a log pipe was down. | [inference] from R3 and OWASP A09 |

## 3. Comparison

| | Postgres table | NATS JetStream stream only | Loki (+ Alloy, Grafana) | Langfuse | OTel logs via collector |
|---|---|---|---|---|---|
| R1 fields, no content | ✓ schema we define | ✓ we define the payload | ✓, but `requester` must not be a label | ✗ traces already hold tool input/output (`record_io`) | ✓ we define the record; it's a pipe, not a store |
| R2 retention ≤ 2 y | ✓ drop monthly partitions | ✓ `max_age` | ✓ compactor `retention_period` | ✗ on self-hosted only in Enterprise Edition | n/a (depends on the store) |
| R3 append-only | ✓ privileges + trigger; owner and superuser can still change it | ✓ `deny_delete`, `deny_purge` can't be turned off; stream delete must be blocked by permissions | ~ delete API exists, can be set to `disabled` per tenant | ✗ traces deletable by UI and API | ✗ |
| R4 admin queries | ✓ SQL | ✗ replay by time and subject only | ✓ LogQL | ~ filter by user in UI | n/a |
| R5 per-person repeat alert | ✓ SQL in the auditor | ~ consumer must keep its own counts | ✓ LogQL `count_over_time ... by (requester)` via ruler, but needs Alertmanager or Grafana | ~ count alerts with a user filter; per-user grouping not confirmed | n/a |
| R6 footprint | ✓ already running | ✓ already running | ✗ Loki + Alloy + Grafana (+ Alertmanager) | ✓ running, but heavy (ClickHouse, MinIO, Redis) | ✓ running (core image) |
| R7 licence | PostgreSQL | Apache-2.0 | **AGPL-3.0** (Loki, Grafana); Alloy Apache-2.0 | MIT core, `ee/` dirs under a separate licence | Apache-2.0 |
| R9 no silent loss | ✓ if writes are synchronous or buffered durably | ✓ publish ack | ✗ stdout scraping can drop | ~ ingestion buffered in S3, but async | ✗ in-memory queue in core collector |

## 4. The options in detail

### 4.1 Postgres table with an INSERT-only writer

**How it works.** A table `audit.event`, partitioned by month on `ts`. Three roles **[inference]**:

- `audit_owner`, `NOLOGIN`, owns the table and partitions. Only migrations and the retention job use it.
- `audit_writer`, used by the auditor: `INSERT` only.
- `audit_reader`, used by admins and the console: `SELECT` only.

**What the privileges give.**

- `DELETE` and `TRUNCATE` are separate privileges, so granting `INSERT` grants neither ([ddl-priv](https://www.postgresql.org/docs/16/ddl-priv.html)).
- But the owner always has all privileges, and "the right to modify or destroy an object is inherent in being the object's owner, and cannot be granted or revoked" ([ddl-priv](https://www.postgresql.org/docs/16/ddl-priv.html)). So the writer must never be the owner.

**Triggers as a second check.**

- A `BEFORE UPDATE OR DELETE` row trigger and a `BEFORE TRUNCATE` statement trigger that raise an exception stop mistakes by anyone, including the owner. `TRUNCATE` triggers exist, "though only `FOR EACH STATEMENT`" ([CREATE TRIGGER](https://www.postgresql.org/docs/16/sql-createtrigger.html)).
- The owner can still remove them: "You must own the table to use `ALTER TABLE`", which includes `DISABLE TRIGGER` ([ALTER TABLE](https://www.postgresql.org/docs/16/sql-altertable.html)).
- `session_replication_role = replica` skips ordinary triggers, and "Only superusers and users with the appropriate `SET` privilege can change this setting" ([runtime-config-client](https://www.postgresql.org/docs/16/runtime-config-client.html), [ALTER TABLE](https://www.postgresql.org/docs/16/sql-altertable.html)).
- So triggers protect against the app and against accidents, not against the DBA. That's the honest limit of this option.

**Row-level security doesn't add much here.**

- Superusers and `BYPASSRLS` roles always bypass it, owners bypass it unless `FORCE ROW LEVEL SECURITY`, and `TRUNCATE` "is not subject to row security" ([RLS](https://www.postgresql.org/docs/16/ddl-rowsecurity.html)).
- Privileges already stop the writer from updating or deleting. RLS would only help to give a reader a filtered view, e.g. a team owner seeing only their coworker's events **[inference]**.

**Retention.** Dropping a partition "can very quickly delete millions of records because it doesn't have to individually delete every record", and it avoids "the `VACUUM` overhead caused by a bulk `DELETE`" ([partitioning](https://www.postgresql.org/docs/16/ddl-partitioning.html)). A monthly job, run as `audit_owner`, drops partitions older than 24 months and creates next month's. `DROP` takes an `ACCESS EXCLUSIVE` lock on the parent; `DETACH ... CONCURRENTLY` needs only `SHARE UPDATE EXCLUSIVE` (same page). At our volume the lock is not an issue **[inference]**. Retention is then "2 years plus at most one month"; drop at 23 months if "2 years at most" is strict.

**pgaudit is a different thing.** pgAudit logs *SQL statements* run against Postgres (session and object auditing) into the Postgres server log, prefixed `AUDIT:` ([pgaudit](https://github.com/pgaudit/pgaudit)). It answers "who ran which query on the database", not "which coworker read which wiki page for whom". It is also "best-effort and not transactional" and can't reliably audit superusers (same page). It could later watch the audit table itself, e.g. log any `ALTER`/`DROP` on it. Licence: PostgreSQL licence ([LICENSE](https://github.com/pgaudit/pgaudit/blob/main/LICENSE)).

**Querying.** Plain SQL: `WHERE requester = 'lee.kowalski' AND outcome = 'refused' AND ts >= date_trunc('month', now()) - interval '1 month' AND ts < date_trunc('month', now())`. An index on `(requester, ts)` per partition **[inference]**.

**Alerting.** Not built in. The auditor runs the rules as SQL (section 5) **[inference]**.

**If Postgres is down.**

- *Direct insert, fail closed:* the gateway refuses the tool call. Simple, but it puts a second database in every tool call's path.
- *Direct insert, fail open:* calls happen without an audit record. Breaks R9.
- *Buffer:* write to a durable queue first and insert later. That's option 4.2 used as the pipe, which is what we recommend.

OWASP asks that logging failures be tested (lost database connectivity, missing permissions) and that they not stop the application from running ([Logging Cheat Sheet](https://cheatsheetseries.owasp.org/cheatsheets/Logging_Cheat_Sheet.html)). A durable buffer satisfies both: the app keeps running while Postgres is down, and nothing is lost **[inference]**.

**Footprint and licence.** Postgres 16 already runs in `docker-compose.yml`. PostgreSQL licence.

### 4.2 NATS JetStream stream

**How it works.** A stream `AUDIT`, subjects `audit.<kind>` (e.g. `audit.tool_call`, `audit.refused`, `audit.guard`, `audit.token`). Fields, from the [Create Stream reference](https://docs.nats.io/reference/jetstream/api/stream/create) and [`server/stream.go`](https://raw.githubusercontent.com/nats-io/nats-server/main/server/stream.go):

| Field | Value | What it does |
|---|---|---|
| `retention` | `limits` | "once this is exceeded old messages are removed" (default) |
| `max_age` | nanoseconds; `0` = unlimited | 2 years = `63072000000000000` if the stream is the store; a few days if it's only the pipe |
| `discard` | `old` or `new` | `new` rejects publishes when full instead of dropping the oldest |
| `deny_delete` | `true` | blocks message deletes via the API; "Cannot be changed once set to true" |
| `deny_purge` | `true` | blocks purges via the API; same rule |
| `allow_rollup_hdrs` | `false` | a rollup header would replace a subject's contents |
| `sealed` | `false` | `true` also stops limits (age) from removing messages, and can't be undone |
| `duplicate_window` | e.g. 2 h | drops a second publish with the same `Nats-Msg-Id` ([streams](https://docs.nats.io/nats-concepts/jetstream/streams)) |

The server enforces the one-way flags: an update fails with "stream configuration update can not cancel deny message deletes", "... can not cancel deny purge" and "... can not unseal a sealed stream" ([`stream.go`](https://raw.githubusercontent.com/nats-io/nats-server/main/server/stream.go)).

**Tamper resistance.** `deny_delete` and `deny_purge` cover message deletes and purges. Deleting the *whole stream* is a different API call, so it has to be blocked with account or user permissions on the JetStream API subjects **[inference; not confirmed on the pages read]**. The nats-server admin, like the Postgres superuser, can still remove the data files.

**Querying.** A consumer can start from a time (`deliver_policy: by_start_time` with `opt_start_time`) and filter by subject (`filter_subject` / `filter_subjects`) ([`consumer.go`](https://raw.githubusercontent.com/nats-io/nats-server/main/server/consumer.go)). That's a replay, not a query. "Lee's refusals last month" means putting the requester in the subject (`audit.refused.<requester>`) or reading the whole month and filtering in code **[inference]**.

**Alerting.** A durable consumer reads every event and keeps counts per requester in memory or in a KV bucket. That is a small stateful service we'd write anyway **[inference]**.

**Guarantees.** Publishes with `Nats-Msg-Id` are deduplicated within `duplicate_window` ([streams](https://docs.nats.io/nats-concepts/jetstream/streams)). ADR 0009 already relies on JetStream confirming a publish before the connector moves on. The NATS pages read for this note didn't spell out what the publish ack guarantees, so we rely on ADR 0009's reading.

**Footprint and licence.** Already running (NATS 2.11, ADR 0009); the gateway already uses its KV buckets (`crates/gateway/src/main.rs`). Apache-2.0.

**Verdict.** A good *pipe* with real append-only guarantees, a poor *query store*.

### 4.3 Grafana Loki (+ Alloy, Grafana, ruler)

**How it works.** Alloy tails container stdout with `loki.source.docker` and pushes to Loki. Grafana queries Loki. The Loki ruler evaluates alert rules.

**Retention.** The compactor enforces it. It's off by default, so logs are kept forever until `compactor.retention_enabled: true`. `limits_config.retention_period` sets the period, and `retention_stream` can set one per label selector (minimum 24 h). Retention changes apply only to logs ingested after the change ([retention](https://grafana.com/docs/loki/latest/operations/storage/retention/)).

**Deletion and tamper resistance.**

- The compactor exposes a delete API for streams, time ranges and line filters. `deletion_mode` is `disabled`, `filter-only` or `filter-and-delete` (default), settable per tenant ([logs-deletion](https://grafana.com/docs/loki/latest/operations/storage/logs-deletion/)). Set it to `disabled` for the audit tenant.
- Loki has no authentication: "You must run an authenticating reverse proxy in front of your services" ([authentication](https://grafana.com/docs/loki/latest/operations/authentication/)). Who may delete is whoever can reach the compactor. The deletion page doesn't describe roles.

**Labels.** Labels must not have "unbounded or infinite values". Keep them to "tens of values", and put high-cardinality values in structured metadata instead ([label best practices](https://grafana.com/docs/loki/latest/get-started/labels/bp-labels/)). So `service`, `event` and `outcome` can be labels. `requester`, `run_id` and `resource` must not be.

**Alerting.** The ruler's rules are Prometheus rules "except they use LogQL for their expressions", and firing alerts go to Alertmanager ([alerting](https://grafana.com/docs/loki/latest/alert/)). A repeat-refusal rule **[inference, not tested]**:

```yaml
groups:
  - name: audit
    rules:
      - alert: RepeatedOffLimitsRefusals
        expr: |
          sum by (requester) (
            count_over_time({service="gateway", event="tool_call", outcome="refused"}
              | json | reason=~"off_limits.*" [24h])
          ) >= 3
        labels: { severity: warn }
        annotations:
          summary: "{{ $labels.requester }} hit 3+ off-limits refusals in 24 h"
```

Getting it into Mattermost needs Alertmanager or Grafana alerting with a webhook. That's one more service.

**Delivery from Docker logs.**

- Alloy keeps a positions file and "can pick up tailing from the same spot" after a restart ([loki.source.docker](https://grafana.com/docs/alloy/latest/reference/components/loki/loki.source.docker/)). The page says nothing about loss or duplicates.
- Docker's default delivery is blocking. In `non-blocking` mode, "When the buffer is full, new messages will not be enqueued". The default json-file driver does no rotation ([Docker logging](https://docs.docker.com/engine/logging/configure/)).
- So lines can be lost if logs rotate or a container is removed before Alloy reads them, or in non-blocking mode **[inference]**. The writer never learns whether the line was stored, so it can't fail closed.

**Footprint.** Loki, Alloy and Grafana are three new containers, plus Alertmanager for the ruler path **[inference]**.

**Licence.** Loki is "AGPL-3.0-only" except listed client and library folders ([LICENSING.md](https://github.com/grafana/loki/blob/main/LICENSING.md)). Grafana is AGPL-3.0 ([LICENSE](https://github.com/grafana/grafana/blob/main/LICENSE)). Alloy is Apache-2.0 ([repo](https://github.com/grafana/alloy)). Running them unmodified internally is generally fine under AGPL, but it's worth a note for Legal **[inference]**.

### 4.4 Langfuse as the store

**What it keeps.** Traces, observations, scores and media. Our gateway already puts tool arguments and results on spans as Langfuse input and output (`record_io` in `crates/gateway/src/gateway.rs`), so traces hold content. That breaks R1 as a store, and it's the reason the audit log should be separate.

**Retention.** "Data retention" deletes traces, observations, scores and media older than the period nightly, with a 3-day minimum. On self-hosted it's listed as "Enterprise Edition" ([data retention](https://langfuse.com/docs/administration/data-retention)). The `ee/` folders are under a separate licence; the rest is MIT ([LICENSE](https://github.com/langfuse/langfuse/blob/main/LICENSE)). So on our OSS install, R2 would need our own deletion job.

**Deletion.** Traces can be deleted one by one or in batches in the UI and via `DELETE /api/public/traces` ([data deletion](https://langfuse.com/docs/administration/data-deletion)). The page doesn't say which roles may do it. That's the opposite of append-only.

**Alerts.** Alerts aggregate observations or scores (e.g. `count`) over a window with a threshold, filtered by fields such as user ID. They notify via Slack, PagerDuty, an HMAC-signed webhook or GitHub Actions. Self-hosted v4 has no alert limit ([alerts](https://langfuse.com/docs/observability/features/alerts)). The page doesn't confirm grouping by user, so "any one person, 3 times in 24 h" isn't confirmed. A webhook could reach Mattermost through a small adapter **[inference]**.

**Ingestion.** Events are written to S3 first and processed by the worker asynchronously, so a database outage shouldn't lose them ([self-hosting](https://langfuse.com/self-hosting)). Traces reach Langfuse via the OTel collector, though, whose default queue is in memory (4.5).

**Verdict.** Keep Langfuse for debugging runs (ADR 0005). Put an `audit_event_id` on the span so an admin can jump from an audit row to its trace **[inference]**.

### 4.5 OpenTelemetry logs through the existing collector

**How it works.** Services emit OTLP log records (the Rust logs SDK is listed as Stable ([Rust](https://opentelemetry.io/docs/languages/rust/))). The collector forwards them. Log records carry TraceId and SpanId, so they correlate with traces ([logs spec](https://opentelemetry.io/docs/specs/otel/logs/)). Loki ingests OTLP natively at `/otlp`; non-label attributes become structured metadata ([Loki OTel](https://grafana.com/docs/loki/latest/send-data/otel/)).

**Is it a cleaner pipe than stdout?** It's cleaner (typed fields, trace links, no scraping), but not more durable.

- The exporter queue is in memory unless `storage` points to an extension such as file storage ([exporterhelper](https://github.com/open-telemetry/opentelemetry-collector/blob/main/exporter/exporterhelper/README.md)).
- The core distribution's current manifest has no `file_storage` extension and no Loki or Postgres exporter ([core manifest](https://raw.githubusercontent.com/open-telemetry/opentelemetry-collector-releases/main/distributions/otelcol/manifest.yaml)). We run core 0.115.0, whose manifest wasn't checked.
- Our collector config already says exports to promptfoo are "retried briefly, then dropped" (`deploy/otel-collector.yaml`).
- The SDK exports in batches in the background, so the service doesn't learn whether a record was stored **[inference]**.

**Verdict.** Good for a second copy (e.g. into Loki later). Not the system of record.

## 5. What good audit logging looks like

| Topic | Guidance | Our design |
|---|---|---|
| **Fields** | Record "when, where, who and what": event time, app and service, user identity, event type, severity, outcome, reason, an interaction id linking events ([OWASP Logging](https://cheatsheetseries.owasp.org/cheatsheets/Logging_Cheat_Sheet.html)) | `ts`, `service`, `requester`, `coworker`, `event`, `outcome`, `reason`, `run_id` (the interaction id), `trace_id` |
| **No sensitive content** | No passwords, tokens or keys; remove, mask or hash sensitive personal data; pseudonymise where identity isn't needed (same) | Never prompts, replies, tool results or flagged text (ADR 0008). Tokens never logged. |
| **Integrity** | "Build in tamper detection so you know if a record has been modified or deleted"; copy to read-only media soon (same). Audit trails need "integrity controls to prevent tampering or deletion", with append-only tables as an example ([OWASP A09](https://top10.owasp.org/2021/A09_2021-Security_Logging_and_Monitoring_Failures)). NIST defines log integrity checking as comparing a file's current message digest with the original ([NIST glossary, SP 800-92](https://csrc.nist.gov/glossary/term/log_file_integrity_checking)) | Append-only by privileges and triggers (v1); a digest per closed month stored elsewhere (production) |
| **Separation of duties** | A separate database account "only used for writing log data"; read access restricted and reviewed; all access to logs recorded ([OWASP Logging](https://cheatsheetseries.owasp.org/cheatsheets/Logging_Cheat_Sheet.html)) | `audit_writer`, `audit_reader`, `audit_owner` |
| **Injection** | Encode data to prevent log injection; prefer structured formats such as JSON ([OWASP Logging](https://cheatsheetseries.owasp.org/cheatsheets/Logging_Cheat_Sheet.html), [A09](https://top10.owasp.org/2021/A09_2021-Security_Logging_and_Monitoring_Failures)) | Typed columns plus `jsonb`; never string-built lines |
| **Retention** | Keep for the required period and no longer (same) | 24 months, partition drop |
| **Agents** | "Log and monitor the activity of LLM extensions and downstream systems", and rate-limit undesirable actions ([OWASP LLM06](https://genai.owasp.org/llmrisk/llm062025-excessive-agency/)) | Every gateway call and refusal; repeat-refusal alert |

**Hash chaining.** Neither OWASP nor the NIST glossary page requires a chain; they ask for tamper *detection*. A per-row chain (`hash = sha256(prev_hash || row)`) is cheap with one writer, but it only helps if the latest hash is kept somewhere the DBA can't edit **[inference]**. For v1 we skip it. For production, hash each closed month and store the digest outside the database (e.g. post it to the admin channel, or object storage with a lock) **[inference]**. We didn't read NIST SP 800-92's own text, only its glossary entry; check section 5 before citing it further.

## 6. Recommendation

### 6.1 v1 (this build)

```
gateway / tokens / agent / connector ──publish (await ack)──▶ stream AUDIT ──▶ auditor ──INSERT──▶ Postgres audit.event
                                                                                 │
                                                                                 └─ alert rules ──▶ REPLIES ──▶ connector ──▶ #platform-admins
```

1. **Stream `AUDIT`.** `retention: limits`, file storage, `max_age` 7 days (a buffer, not the store), `discard: new`, `deny_delete: true`, `deny_purge: true`, `duplicate_window` 2 h. The message id is the event id (a ULID) **[inference]**.
2. **Publishers await the ack.**
   - The gateway publishes the event *before* calling the MCP server for allowed calls, and before returning a refusal.
   - If the publish fails, it returns "unavailable". The worker already treats that as `Nak` with a delay and a circuit breaker (ADR 0009). That's **fail closed** without losing the job.
3. **`auditor`, a new small Rust binary** (or a task in the connector **[inference]**).
   - A durable pull consumer inserts each event with `ON CONFLICT (event_id, ts) DO NOTHING`, then acks.
   - If Postgres is down, events wait in the stream for up to 7 days.
4. **Postgres: database `coworker_audit`, table `audit.event`**, partitioned by month.
   - Columns: `event_id`, `ts`, `service`, `event`, `run_id`, `trace_id`, `requester`, `coworker`, `config_version`, `audience`, `tool_or_rule`, `resource_system`, `resource_id`, `outcome`, `reason`, `detail jsonb`.
   - Roles as in 4.1, and triggers rejecting `UPDATE`, `DELETE` and `TRUNCATE`.
   - A monthly job (in the auditor, as `audit_owner`) creates next month's partition and drops partitions older than 24 months.
5. **Alerts, evaluated by the auditor after each insert and every minute:**
   - **Repeat:** `count(*) WHERE requester = $1 AND outcome = 'refused' AND reason LIKE 'off_limits%' AND ts > now() - interval '24 hours'` reaches 3. Alert once per requester per 24 h; record the alert itself as an audit event.
   - **Spike:** refusals or guard blocks in the last 15 min above a fixed threshold, and above N times the same window's 7-day average.
   - The alert is posted via the `REPLIES` stream to a platform-admin channel, so only the connector holds bot tokens (ADR 0009).
6. **Admin queries.** Read-only SQL as `audit_reader` for v1 (a documented `xtask audit` command or a few saved queries); a console page later **[inference]**.

**Why this fits.** No new infrastructure, only a table and a small binary. Open licences: PostgreSQL and Apache-2.0. Real append-only guarantees in the pipe, and privilege-based append-only in the store.

### 6.2 Production

- **NATS:** `AUDIT` with 3 replicas, as for `RUNS` (ADR 0009). Deny stream delete and update on `AUDIT` to everyone but a break-glass admin via JetStream API permissions (to be confirmed in the NATS auth docs).
- **Postgres:**
  - the owner role is held by a separate platform-security admin, not the app team;
  - pgAudit on the audit database to log DDL and any access by the owner or superuser;
  - backups kept no longer than the 24-month window.
- **Integrity:** at month end, the auditor computes a digest of the closed partition. It stores the digest outside Postgres and posts it to the admin channel. An audit can recompute it.
- **Second copy (optional):** OTel log records to the collector, then Loki, for full-text search next to traces. Only if the team already runs Grafana; the AGPL note applies.

### 6.3 Code changes this implies

| Where | Today | Change |
|---|---|---|
| `crates/gateway/src/gateway.rs` `tool_call` | `tracing::info!` to stdout, after the call | Build an `AuditEvent` and publish it to `AUDIT` with an await; fail closed. Keep the stdout line for debugging. |
| `tool_call.arguments` | Full JSON arguments, which include search text typed by the user | Log resource ids (repo, page id, project, channel) and the tool. Drop or hash free-text queries, which are content **[inference: needs a decision, see open questions]**. |
| `crates/gateway/src/tokens.rs` `token_refused` | `status`, `reason`, no requester or coworker | Add requester (from the post or eval context once known), coworker, post id and job id. If the requester can't be known, log `requester: null` with the post id. |
| `token_issued` | stdout | Audit event. |
| `crates/agent/src/api.rs` intake refusal (line ~166) | `tracing::warn!` | Audit event (`event: intake_refused`, rule). |
| `crates/agent/src/guard.rs` `Guards::record` | span event and `tracing::info!` | Audit event per non-allow verdict: `{stage, rule, detector, action, score}`, never the flagged text (ADR 0008). Workers need a NATS client, which they already have for `RUNS`. |
| `crates/connector` | drops off-limits events (ADR 0006, layer 3) | Audit event `intake_dropped` with channel id and poster. Also for bot-membership removals (layer 2). |
| Off-limits list and coworker config changes | versioned (ADR 0006, 0007) | Audit event per change, with the admin and the version. |
| `crates/core` | none | `audit` module: the `AuditEvent` type, one `publish` helper, the subject names. One place for the schema. |
| New `auditor` binary and migrations | none | Consumer, insert, partitions, retention, alert rules. |
| `docker-compose.yml`, `postgres-init/` | none | `coworker_audit` database, the three roles, the `auditor` service. |

## 7. Open questions

1. **Are search queries content?** "payroll for lee" typed into `search_docs` says a lot. Options: keep queries, hash them, or keep only their length and the resources returned. ADR 0008's "never content" suggests dropping them, but then a refusal is harder to explain.
2. **Is requester personal data with its own retention rule?** If Foo's AI policy or HR says audit identities must be pseudonymised after N months, partition drop no longer suffices.
3. **Fail closed on every call, or only on refusals?** Publishing before each allowed call adds a JetStream round trip per tool call. It's probably a few ms locally, but this wasn't measured.
4. **Who receives alerts, and can the alert name the person?** Posting "lee hit 3 off-limits refusals" to a channel is itself a disclosure. Maybe the alert says "a requester" with a link to the audit query.
5. **"2 years at most" exactly:** drop at 23 or at 24 complete months? Legal to confirm.
6. **NATS stream-delete protection:** confirm the JetStream API permission subjects for blocking `STREAM.DELETE` and `STREAM.UPDATE` on `AUDIT` in the NATS auth docs.
7. **Collector distribution:** if OTel logs become a second copy, check whether the 0.115.0 core image or contrib is needed for a persistent queue.
8. **NIST SP 800-92:** only its glossary entry was checked. Read section 5 (log storage and protection) before relying on it in an audit.

## Sources

- PostgreSQL 16, Privileges: https://www.postgresql.org/docs/16/ddl-priv.html
- PostgreSQL 16, Row Security Policies: https://www.postgresql.org/docs/16/ddl-rowsecurity.html
- PostgreSQL 16, CREATE TRIGGER: https://www.postgresql.org/docs/16/sql-createtrigger.html
- PostgreSQL 16, ALTER TABLE: https://www.postgresql.org/docs/16/sql-altertable.html
- PostgreSQL 16, Client connection defaults (`session_replication_role`): https://www.postgresql.org/docs/16/runtime-config-client.html
- PostgreSQL 16, Table partitioning: https://www.postgresql.org/docs/16/ddl-partitioning.html
- pgAudit README and licence: https://github.com/pgaudit/pgaudit, https://github.com/pgaudit/pgaudit/blob/main/LICENSE
- NATS, Streams: https://docs.nats.io/nats-concepts/jetstream/streams
- NATS, Create Stream API reference: https://docs.nats.io/reference/jetstream/api/stream/create
- nats-server source, `stream.go` (StreamConfig, update checks): https://raw.githubusercontent.com/nats-io/nats-server/main/server/stream.go
- nats-server source, `consumer.go` (ConsumerConfig, deliver policies): https://raw.githubusercontent.com/nats-io/nats-server/main/server/consumer.go
- Loki, Retention: https://grafana.com/docs/loki/latest/operations/storage/retention/
- Loki, Log entry deletion: https://grafana.com/docs/loki/latest/operations/storage/logs-deletion/
- Loki, Label best practices: https://grafana.com/docs/loki/latest/get-started/labels/bp-labels/
- Loki, Alerting and recording rules: https://grafana.com/docs/loki/latest/alert/
- Loki, Authentication: https://grafana.com/docs/loki/latest/operations/authentication/
- Loki, Ingesting OpenTelemetry logs: https://grafana.com/docs/loki/latest/send-data/otel/
- Loki licensing: https://github.com/grafana/loki/blob/main/LICENSING.md
- Grafana licence: https://github.com/grafana/grafana/blob/main/LICENSE
- Grafana Alloy repo (licence): https://github.com/grafana/alloy
- Alloy, `loki.source.docker`: https://grafana.com/docs/alloy/latest/reference/components/loki/loki.source.docker/
- Docker, Configure logging drivers: https://docs.docker.com/engine/logging/configure/
- Langfuse, Data retention: https://langfuse.com/docs/administration/data-retention
- Langfuse, Data deletion: https://langfuse.com/docs/administration/data-deletion
- Langfuse, Alerts: https://langfuse.com/docs/observability/features/alerts
- Langfuse, Self-hosting (ingestion architecture): https://langfuse.com/self-hosting
- Langfuse licence: https://github.com/langfuse/langfuse/blob/main/LICENSE
- OpenTelemetry, Rust: https://opentelemetry.io/docs/languages/rust/
- OpenTelemetry, Logs specification: https://opentelemetry.io/docs/specs/otel/logs/
- OpenTelemetry Collector, exporterhelper (queue, retry): https://github.com/open-telemetry/opentelemetry-collector/blob/main/exporter/exporterhelper/README.md
- OpenTelemetry Collector core distribution manifest: https://raw.githubusercontent.com/open-telemetry/opentelemetry-collector-releases/main/distributions/otelcol/manifest.yaml
- OWASP Logging Cheat Sheet: https://cheatsheetseries.owasp.org/cheatsheets/Logging_Cheat_Sheet.html
- OWASP Top 10 2021, A09 Security Logging and Monitoring Failures: https://top10.owasp.org/2021/A09_2021-Security_Logging_and_Monitoring_Failures
- OWASP Top 10 for LLM Applications 2025, LLM06 Excessive Agency: https://genai.owasp.org/llmrisk/llm062025-excessive-agency/
- NIST glossary, log file integrity checking (from SP 800-92): https://csrc.nist.gov/glossary/term/log_file_integrity_checking
- Local: `docs/adr/0001`, `0006`, `0008`, `0009`; `crates/gateway/src/gateway.rs`, `crates/gateway/src/tokens.rs`, `crates/gateway/src/main.rs`, `crates/agent/src/api.rs`, `crates/agent/src/guard.rs`, `deploy/otel-collector.yaml`, `docker-compose.yml`.
