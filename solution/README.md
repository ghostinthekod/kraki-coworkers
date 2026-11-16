# Coworker platform

Agentic coworkers that any team at Foo can set up and use in Mattermost. Foo Corp's systems are described in the [root README](../README.md); everything here runs on top of them. Run the commands below from this folder (`solution/`).

Start with **[docs/index.html](docs/index.html)**, the landing page: the three ways to talk to a coworker, how to run it, the tools we built, the demo questions and every document. [GUIDE.md](GUIDE.md) has the details: what we added, where it runs and how to reach it. The design is in [docs/architecture.html](docs/architecture.html) and [docs/adr/](docs/adr/). The plan and tickets are in [docs/plan.md](docs/plan.md) and [docs/tickets/](docs/tickets/README.md).

## Prerequisites

- Docker with Compose v2.
- Rust (stable), for `cargo xtask`.
- [Ollama](https://ollama.com) on the host, with an openly licensed model pulled (see [docs/models.md](docs/models.md)):
  ```sh
  ollama pull qwen3:14b
  ```
  `cargo xtask up` turns it into `qwen3:14b-8k` (the same weights with an 8,192-token context) from `ollama/qwen3-14b-8k.Modelfile`.
- The prompt-injection classifier (~740 MB, Apache-2.0), pinned and checksummed: `cargo xtask models`.
- Memory: about 2 GB for the Foo stack, plus several GB for the optional observability profile (Langfuse and ClickHouse).

## Commands

`cargo xtask` works from the repo root or from `solution/` (each has the alias in `.cargo/config.toml`).

```sh
cargo xtask up --observability   # Foo stack + agent + OTel Collector + Langfuse (drop the flag to skip Langfuse)
cargo xtask eval                 # one eval run of the default test set; exit code = every trial passed
                                 #   --set <name> runs another set (saved in the viewer's Tests page)
                                 #   --config eng-api-gateway@3 runs a coworker's cases against a stored config version
cargo xtask view                 # eval viewer on http://localhost:15600 over evaluation/eval-results/runs
cargo xtask models               # download the injection classifier into models/ (once)
cargo xtask bootstrap            # the per-system keys again (the first `up` makes them); --force for new ones
cargo xtask redteam run          # the pinned red-team suite (36 attacks), graded by code
cargo xtask smoke                # 7 questions posted to @kraki in Mattermost as real users, answers checked
cargo xtask smoke-setup          # /kraki create, edit, scope, pause, delete through real Mattermost; token refusals
cargo xtask explainer            # rebuild docs/explainer.html, the clickable explainer (checks every ADR and ticket appears)
node docs/diagrams/build.js      # re-render the D2 diagrams in docs/diagrams/src (needs the D2 CLI)
node docs/md-viewer/build.js     # re-pack the Markdown files the docs link to, for the in-page viewer
cargo xtask smoke-writes         # @kraki drafts a ticket; only the asker can approve; filed in Redmine as Kraki; reject files nothing
cargo xtask smoke-audit          # 3 refused questions by one person give one alert (channel and page); no content stored
cargo xtask audit --requester lee.kowalski --since 1d   # the audit log, read-only
cargo xtask mobile-web           # the Kraki mobile app in a browser on http://localhost:8098 (needs Flutter)
cargo xtask flutter test         # any Flutter command, run in mobile/ (pub get, analyze, test, run ...)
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
