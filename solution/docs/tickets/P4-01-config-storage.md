# P4-01: Versioned coworker config

**Phase:** 4, Config and setup · **Status:** done · **Depends on:** [P1-10](P1-10-first-coworkers-and-cases.md)
**References:** ADR 0007, ADR 0015

## Goal

Configs as immutable versions.

## Tasks

- [x] Storage, versions, `config_version` on every run.
- [x] Templates and platform layer as code.
- [x] Save-time check of team instructions.

## Done when

- Evals run against a chosen config version.

## As built (2026-11-14)

- **Store (ADR 0015):** NATS KV bucket `coworker-configs`: `current.<id>` (compare-and-set) and `version.<id>.<n>` (written once). `coworker_core::config_store::Configs`: `current`, `version`, `list`, `history`, `save(config, expected_version)`, `watch`. A save from a stale version is refused as a conflict.
- **Seeds:** the phase 1 coworkers (`config::seeds`) are written once by whichever service starts first; Kraki keeps version 3, the others 1. Without NATS the services use the seeds, read-only.
- **Record:** owned and serialisable, with `owner`, `co_owners` (at most 3), `status` (active, paused, deleted) and `change` (who, when, note). Older records without them still load.
- **Templates and the platform layer stay code:** a config names its template by id; the template's version (`engineering-team/v4`) and the platform layer's (`platform/v4`) are recorded with `config_version` on every run (span attributes and `x_agent`). A fourth template, `generic`, for teams that fit none of the others.
- **Save-time check** (`config::check`), in the store, so every writer gets it: instructions at most 4,000 characters, no secrets (the guardrails' rules, now in `coworker_core::detect`), no override attempts (the injection rules), nothing off limits, limits only lowered, at most 3 co-owners.
- **Runs use the token's version:** the run token service returns `config_version`, and the worker loads exactly that version.
- **Evals against a chosen version:** `cargo xtask eval --config eng-api-gateway@3` (repeatable). The version goes into the signed eval context; the eval agent and the token service both load it; `grade_outcome.js` fails a trial that ran another version; the pin is kept in the run's `runMeta.config_versions`.
- **Checked:** unit tests for the save check and old records; an integration test against the real NATS in a throwaway bucket (versions, conflicts, history, the check; `cargo test -p coworker-core --features queue -- --ignored config_store`); an eval run pinned to `eng-api-gateway@3` (one try per case): 26 of 29 pass, and every Kraki case ran on version 3 with `engineering-team/v4` recorded. The three failures (C3, D2, D3) are the cases that already failed most in the phase 2 run (2, 3 and 0 of 5), not a change from the store. Smoke 6 of 6.
