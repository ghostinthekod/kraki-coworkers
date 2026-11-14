---
status: accepted
---

# Coworker configs are stored as immutable versions in NATS KV

ADR 0007 says every coworker is one config, saved as immutable versions, and every run records the version it used. Phases 1–3 kept the configs in code. Phase 4 needs a store: `/kraki` (ADR 0004) creates and changes coworkers while the platform runs, and the connector, the agent workers, the eval agent and the run token service must all see the change within seconds.

We decided: **the configs live in a NATS JetStream key-value bucket, `coworker-configs`**, next to the job queue's buckets (ADR 0009). NATS already runs, every service that needs configs already connects to it, and its key-value store has the two things versioning needs: create-only writes and compare-and-set.

## How it works

| Key | Holds | Written |
|---|---|---|
| `current.<id>` | the current version (JSON) | only by compare-and-set against the revision the editor started from |
| `version.<id>.<n>` | every version ever saved | once, never changed |

- **Saving** takes the version the editor started from. If someone saved in between, the save is refused ("someone saved version 5 in the meantime"), so a change is never overwritten silently.
- **The save-time check** (ADR 0007) runs in the store itself, so every writer gets it: team instructions at most 4,000 characters, no secrets, no attempts to override the platform layer, nothing off limits in scope, limits only lowered, at most 3 co-owners.
- **Seeds:** the coworkers the platform starts with are code (`config::seeds`). A service that finds no version of a seed writes it once; after that the store is the truth.
- **Runs record the version:** the run token carries `config_version`, and the worker loads exactly that version. Evals can name one (`cargo xtask eval --config eng-api-gateway@3`): it travels in the signed eval context, so a run can be repeated against an older config.
- **Followers:** the connector watches `current.>` and starts a new coworker's bot, or stops a deleted one, within seconds.
- **Bot tokens** sit in a second bucket, `bot-tokens`: written by setup when it creates a bot, read by the connector.
- **Without NATS** (unit tests, a bare `cargo run`), services fall back to the seeds, read-only.

## Considered options

- **A Postgres table.** Postgres already runs (for Mattermost and, per ADR 0013, the audit log). Rejected for now: one more connection, schema and migration per service, for a few hundred small records that change a few times a day. It's the natural place once the web console (ADR 0004) needs queries such as "every coworker that reads project X". Moving is a loader change: the record shape stays.
- **Configs as files in a Gitea repository.** Rejected for team coworkers (ADR 0004): most teams have no Gitea accounts. Templates and the platform layer stay code.
- **Keep them in code.** Rejected: teams couldn't create or change a coworker without a release.

## Consequences

- **NATS becomes the source of truth for configs**, so its storage needs the same backups as the job queue: file storage on a persistent volume (it is), and in production a 3-node cluster with replicated buckets.
- **The bucket has no access control locally.** Any service on the NATS connection could write a config or read a bot token. Production uses NATS accounts: setup may write `coworker-configs` and `bot-tokens`; the connector may read `bot-tokens`; everyone else may only read `coworker-configs`.
- **History is kept forever** (one small record per change). Deleting a coworker marks it deleted in a new version; its history stays for audits.
