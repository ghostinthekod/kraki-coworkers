# P0-04: Observability profile: OTel Collector and Langfuse in Compose

**Phase:** 0, Walking skeleton and eval harness · **Status:** done · **Depends on:** none
**References:** ADR 0005

## Goal

An opt-in Compose profile that stores every trace in Langfuse through one OTel Collector, without changing how the Foo stack starts.

## Tasks

- [x] Add services under `profiles: [observability]`: `otel-collector`, `langfuse-web`, `langfuse-worker`, `clickhouse`, `redis`, `minio` (+ bucket init).
- [x] Create the `langfuse` database on the existing Postgres (extend `postgres-init`).
- [x] Collector: OTLP/HTTP receiver; export to Langfuse's OTLP endpoint with the project keys; a second exporter to promptfoo's OTLP receiver.
- [x] Provision a Langfuse org, project and API keys on first start (headless init env vars); write keys to a gitignored `.env.local`.
- [x] Bind every port to 127.0.0.1, like the rest of the stack.

## Done when

- `docker compose -p kraki up -d --wait` still starts only the Foo stack.
- `docker compose -p kraki --profile observability up -d --wait` starts Langfuse; a test span sent to the Collector appears in Langfuse.

## Notes

- Langfuse keeps local-only default credentials (all ports bound to 127.0.0.1). Override any `LANGFUSE_*` value in `.env` before Langfuse's **first** start; the keys are provisioned once. `cargo xtask up` only generates `EVAL_CONTEXT_KEY`.
- Langfuse web runs on **3100** (Gitea has 3000); the Collector's host port is **14318** (4318 was taken on the dev machine).
- Langfuse v4 has no `GET /api/public/traces/{id}`; read traces back with `GET /api/public/v2/observations?traceId=...`.
