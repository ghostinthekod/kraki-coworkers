---
status: accepted
---

# Jobs go through NATS JetStream; a Mattermost connector and stateless agent workers are separate services

Every run starts as a job: a mention, a DM, a thread reply or a schedule. The job has to survive outages. If the gateway, the agent or Mattermost is down, the request must still be answered later, never lost and never answered twice. We also want to add agent workers when load grows, with any worker able to take any job.

We decided on three things:

1. **The queue is NATS JetStream**, not a Postgres table and not Kafka.
2. **The Mattermost connector is its own service.** It listens to Mattermost, adds jobs and posts replies. It is the only service that holds bot tokens.
3. **Agent workers are stateless and interchangeable.** Run as many as needed. They hold no keys to Foo's systems; their only secret is the worker pool's shared Keycloak login (ADR 0010).

This replaces the "Postgres table" queue in ADR 0003. ADR 0003's decision (no plugin, one WebSocket per bot) stays.

## How it works

```
Mattermost ──WebSocket──▶ connector ──publish──▶ stream RUNS ──▶ consumer "workers" ──▶ worker 1..N
    ▲                        │                                                          │
    └──── reply in thread ───┘◀────────────── stream REPLIES ◀──────────── reply ───────┘
```

### Streams, subjects and buckets

| What | NATS object | Settings |
|---|---|---|
| Jobs | Stream `RUNS`, subjects `runs.<coworker>.<source>` (source: `mention`, `dm`, `thread`, `schedule`) | Work-queue retention (a message is deleted once handled), file storage, 3 replicas in production, duplicate window 2 h, `max_age` 48 h as a backstop |
| Workers | One durable pull consumer, `workers`, on `RUNS` | `ack_wait` 60 s (kept alive while a run is going), `max_ack_pending` = how many runs may go at once in total, `max_deliver` unlimited (we count real failures ourselves) |
| Replies (outbox) | Stream `REPLIES`, subjects `replies.<coworker>` | Work-queue retention. The message id is the job id, so a reply is never posted twice. |
| Job status | KV bucket `job-status`: `queued`, `running`, `done`, `failed`, `expired`, and the number of real failures | TTL 48 h |
| "Post used" (run token service) | KV bucket `post-tokens`, key `<post>.<coworker>`, value the job id | TTL 24 h |
| Catch-up cursor | KV bucket `connector`: the last post seen per channel | none |
| Who is active | KV key with a short TTL as a lease, for the connector and the scheduler | TTL 15 s, refreshed by the holder |

### No partitions

In Kafka, parallelism is the number of partitions. A slow message blocks everything behind it in its partition, and a ninth worker on eight partitions sits idle. JetStream needs no partitions for parallelism: all workers share one consumer, each message is acknowledged on its own, and a new worker starts taking jobs as soon as it connects. A slow model call blocks only itself.

Partitions would only buy ordering per key, for example per thread. We don't need it. A worker reads the whole thread when it starts, so a second quick question in the same thread sees the first one anyway. If we ever do need it, JetStream can split subjects into numbered partitions (`{{partition(n, …)}}`) with one ordered consumer each. We would add that then.

### The life of a job

1. **The connector hears a post** on a bot's WebSocket and filters it (ADR 0003, ADR 0006).
2. **It publishes the job** to `runs.<coworker>.<source>` with the header `Nats-Msg-Id: <post>:<coworker>`. JetStream drops a second publish with the same id. The connector moves its catch-up cursor forward **only after** JetStream has confirmed the publish. Then it adds a ⏳ reaction and writes `queued` to `job-status`.
3. **A worker takes the job.** It checks the job's age first: older than 24 h means it is expired (step 7).
4. **The worker runs it.** It asks the run token service for a token (ADR 0001), runs the model and tools, and every 30 s tells JetStream it is still working (`AckKind::Progress`). If the worker dies, the job comes back to another worker after `ack_wait`.
5. **The worker publishes the reply** to `REPLIES` with the job id as message id, then acknowledges the job.
6. **The connector posts the reply** in the thread, swaps ⏳ for ✅, and acknowledges the reply message. If Mattermost is down, the reply waits in the stream.
7. **Expired jobs** are dropped (`Term`) with a "Sorry, I couldn't get to this. Please ask again." reply.

### What the worker does when something fails

| Failure | Example | Worker does |
|---|---|---|
| **Unavailable** | Gateway, token service or model unreachable, timeout, 502/503 | Gives the job back with a delay (`Nak`), and its circuit breaker **stops fetching** for a while, so waiting jobs are not delivered again and again. Does **not** count as a failure of the job. |
| **Refused** | 403 off limits, 404 no such post, 409 job already done | Posts the refusal, drops the job (`Term`). |
| **Failed** | Model error, broken reply | Counts the failure in `job-status`, retries after 30 s, and after 3 failures posts the fallback reply and drops the job. |

The connector watches `job-status`. If a job is still `queued` after 3 minutes, it posts once in the thread: "I'm delayed, I'll answer when I'm back."

### Two run token rules change

ADR 0001's token checks assumed a run starts within minutes of the post. With outages that is no longer true:

- **Post age.** The token service refuses posts older than **24 h** (it was "a few minutes"). Replay protection comes from the `post-tokens` record, not from age.
- **"Used once" means one job, not one token.** The first token for a post creates the `post-tokens` key, with JetStream's atomic `create`, which fails if the key exists. A later token for the same post and coworker is allowed while that job is not finished, up to 3 attempts. That covers a run that outlives its 15-minute token, or a retry after an outage. Once the job is `done`, no more tokens. A misbehaving agent gains nothing: every token is for the same person, post and coworker.

### What runs where

| Service | Instances | Holds |
|---|---|---|
| Mattermost connector | 1 active, 1 standby (lease in KV) | Bot tokens |
| Agent workers | Any number | Only the shared Keycloak login of the worker pool (ADR 0010). Gets a run token per job. |
| Scheduler | 1 active (lease in KV); publishes `runs.<coworker>.schedule` | Nothing |
| Run token service and gateway | Any number | Run token key |
| NATS | 1 in Compose, 3 in production | Jobs, replies, KV |

`cargo xtask nats-setup` creates the streams, consumer and buckets. The eval endpoint stays on the agent and skips the queue: promptfoo calls it directly, as before (ADR 0005).

## Considered options

- **Postgres table with `FOR UPDATE SKIP LOCKED`.** No new service, and "post used" plus "job created" fit in one transaction. Not chosen: we want the queue out of the shared database, and JetStream already has per-message acknowledgement, redelivery, delays, duplicate dropping and a key-value store. With Postgres all of that would be our own code.
- **Kafka.** A log, not a queue. Parallelism is capped by partitions, one stuck job blocks its partition, there is no per-message retry or delay, there is no duplicate check on content, and it is a heavy cluster for a few thousand jobs a day. Kafka 4's queue-style share groups are still new.
- **Valkey/Redis Streams.** Consumer groups and reclaiming exist, but duplicate dropping, delayed retry, dead letters and lease keep-alive are all hand-written (Lua and background loops). Data lives in memory with asynchronous replication, so a crash or failover can lose jobs. Redis itself is no longer under an open licence (Valkey is).
- **RabbitMQ.** A real queue with per-message acknowledgement and dead-letter queues. Not chosen: heavier to run than one NATS binary, has no key-value store for cursors, leases and "post used", and a duplicate check would still be ours.
- **Agent service owns intake and queue (the earlier design).** If the agent service is down, nothing is heard and nothing is queued, and scaling the agent also multiplies the WebSockets. Splitting them fixes both.

## Consequences

- **One more service: NATS 2.11** (Go, Apache-2.0, one ~20 MB binary). One instance in Compose, three in production for the replicated streams.
  > **Update (2026-11-15):** upgraded to NATS 2.14.10. The 2.11 line reached end of life with 2.11.17 on 2026-04-27. The stored streams and buckets carried over unchanged.
- **Outages delay answers but lose nothing.** Gateway, model or workers down: jobs wait in `RUNS`. Connector down: posts wait in Mattermost and are picked up from the cursor, replies wait in `REPLIES`. NATS down: the connector does not move its cursor and catches up later.
- **Workers scale freely** and hold no credentials. The limit is model capacity, not workers.
- **No transaction across systems.** "Post used" (KV) and "job published" (stream) are two writes. That is safe: the `Nats-Msg-Id` and the `post-tokens` key each stop duplicates on their own, and the cursor only moves after a confirmed publish.
- **The duplicate window is 2 hours, not forever.** Catch-up starts from the cursor, so old posts are not published again, and `post-tokens` is a second guard for 24 h.
- **Fair sharing per coworker is ours to enforce.** `max_ack_pending` limits all runs together, not per coworker. Workers check a per-coworker running count in `job-status` and give a busy coworker's job back with a short delay (P2-05).
- **Retention** (Foo's 2-year rule) is easy to meet: jobs are deleted when handled and expire after 48 h at most.

## Rust

`async-nats` (Apache-2.0) covers streams, consumers and KV. Shared job, reply and status types go in `crates/core`. The connector is a new `crates/connector`. The worker loop lives in `crates/agent`.
