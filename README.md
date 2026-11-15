# Foo Corp internal systems

A local copy of Foo Corp's internal tools, pre-filled with people, teams and history.

The Kraki coworker platform in [solution/](solution/README.md) runs on top of it.

| System | URL | Admin login |
|---|---|---|
| Mattermost (chat) | http://localhost:8065 | `admin` / `Foo-Admin-2026!` |
| Gitea (code) | http://localhost:3000 | `foo-admin` / `Foo-Admin-2026!` |
| BookStack (wiki) | http://localhost:6875 | `admin@foo.example` / `Foo-Admin-2026!` |
| Redmine (tickets) | http://localhost:3080 | `admin` / `Foo-Admin-2026!` |

Every employee has an account, e.g. `lee.kowalski` / `Foo-User-2026!` (BookStack uses the email, `lee.kowalski@foo.example`).

## Start

Needs Docker with Compose and about 2 GB of free memory.

```sh
docker compose -p kraki up -d --wait
```

The first start restores everything from `seed/` (under a minute).

## Reset

```sh
docker compose -p kraki down -v
```

# Coworker platform

Start with [GUIDE.md](GUIDE.md): what we added, where it runs and how to reach it. The design is in [docs/architecture.html](docs/architecture.html) and [docs/adr/](docs/adr/). The plan and tickets are in [docs/plan.md](docs/plan.md) and [docs/tickets/](docs/tickets/README.md).

## Prerequisites

- Docker with Compose v2.
- Rust (stable), for `cargo xtask`.
- [Ollama](https://ollama.com) on the host, with an openly licensed model pulled (see [docs/models.md](docs/models.md)):
  ```sh
  ollama pull qwen3:14b
  ```
- The prompt-injection classifier (~740 MB, Apache-2.0), pinned and checksummed: `cargo xtask models`.
- Memory: about 2 GB for the Foo stack, plus several GB for the optional observability profile (Langfuse and ClickHouse).

## Commands

```sh
cargo xtask up --observability   # Foo stack + agent + OTel Collector + Langfuse (drop the flag to skip Langfuse)
cargo xtask eval                 # one eval run of the default test set; exit code = every trial passed
                                 #   --set <name> runs another set (saved in the viewer's Tests page)
                                 #   --config eng-api-gateway@3 runs a coworker's cases against a stored config version
cargo xtask view                 # eval viewer on http://localhost:15600 over evaluation/eval-results/runs
cargo xtask models               # download the injection classifier into models/ (once)
cargo xtask bootstrap            # per-system keys for the MCP servers, plus the eval-only P5 wiki page (once)
cargo xtask redteam run          # the pinned red-team suite (36 attacks), graded by code
cargo xtask smoke                # 7 questions posted to @kraki in Mattermost as real users, answers checked
cargo xtask smoke-setup          # /kraki create, edit, scope, pause, delete through real Mattermost; token refusals
cargo xtask explainer            # rebuild docs/explainer.html, the clickable explainer (checks every ADR and ticket appears)
cargo xtask smoke-writes         # @kraki drafts a ticket; only the asker can approve; filed in Redmine as Kraki; reject files nothing
cargo xtask smoke-audit          # 3 refused questions by one person give one alert (channel and page); no content stored
cargo xtask audit --requester lee.kowalski --since 1d   # the audit log, read-only
cargo xtask down                 # stop everything (--volumes also resets the seed and Langfuse)
```

`cargo xtask up` creates a gitignored `.env` with a random `EVAL_CONTEXT_KEY` and `LLM_MODEL`.
Every command, its options, what it writes and common problems: [docs/xtask.md](docs/xtask.md).

| Service | URL | Notes |
|---|---|---|
| Agent API | http://localhost:8090/v1/chat/completions | OpenAI-compatible; `model` = a coworker id (`eng-api-gateway`, `it-helpdesk`) |
| Langfuse | http://localhost:3100 | `admin@foo.example` / `Foo-Admin-2026!`; project `foo-coworkers` |
| Eval viewer | http://localhost:15600 | started by `cargo xtask view` |
| OTel Collector | http://localhost:14318 | OTLP/HTTP, for running the agent outside Docker |
| Alerts page | http://localhost:8096 | `admin` / `Foo-Admin-2026!`; guardrail alerts from the audit log (ADR 0013, 0014) |
| Keycloak | http://localhost:8180 | admin console: `admin` / `Foo-Admin-2026!`; realm `foo` (the worker pool's login, ADR 0010) |

**Coworkers in Mattermost:** a channel admin runs `/kraki create` in a team channel; `/kraki help` lists the rest. In the seed, `admin` is the channel admin of every team channel.

Run the agent's unit tests with `cargo test --workspace`. They need no model; the agent has a deterministic mock.
