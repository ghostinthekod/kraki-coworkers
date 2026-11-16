# Guide

The landing page is [docs/index.html](docs/index.html): open it in a browser for the overview, the demo questions and links to every document. This page tells you what we added to the Foo stack, where each part runs, and how to reach it. The design itself is in [docs/architecture.html](docs/architecture.html). To click through it instead, open [docs/explainer.html](docs/explainer.html) from the repo: the parts, the decisions, the build story phase by phase, and step-by-step walkthroughs.

## 1. The extra tools

Besides the four Foo systems (Mattermost, Gitea, BookStack, Redmine), we use three tools to test and observe the coworkers. All three are open source and run locally in Docker or from this repo. Nothing is sent to an outside service.

| Tool | What we use it for | Where it runs | How to reach it |
|---|---|---|---|
| **promptfoo** 0.125.1 | Runs the eval suite: sends each test question to the agent, 5 times, and grades the replies. | A short-lived Docker container (Compose profile `eval`). It starts for one run and then exits. | No web page. Start it with `cargo xtask eval`. Results are saved to `evaluation/eval-results/runs/*.json`. |
| **Our eval viewer** | Shows the saved runs: each case's 5 tries side by side, the tools the agent called, the sources it cited, the grader verdicts, and two runs compared case by case. Its **Tests** page lists every test case: comment on a case, copy one and edit it, and save a set of cases for the next run. | A small local web server started by `cargo xtask`. The page is `evaluation/eval-viewer/index.html`. | http://localhost:15600 after `cargo xtask view` |
| **Langfuse** 4.77.0 | Stores the traces: every step of every try (model calls, tool calls, gateway checks), plus promptfoo's scores. | Docker (Compose profile `observability`), with ClickHouse, Redis (Valkey) and MinIO as its storage. It uses the existing Postgres. | http://localhost:3100. Sign in as `admin@foo.example` / `Foo-Admin-2026!`. Project: `foo-coworkers`. |
| **OpenTelemetry Collector** 0.115.0 | Collects traces from the agent, gateway and MCP servers and forwards them to Langfuse and to promptfoo. | Docker (profile `observability`) | Nothing to open. It listens on http://localhost:14318 (OTLP/HTTP). |

Why we built our own viewer: neither promptfoo's nor Langfuse's screens show one case's 5 tries next to what the agent did, or compare two runs case by case. The viewer links into Langfuse when you want the full trace.

We don't run promptfoo's own web UI. Our viewer reads the same result files.

## 2. Everything that runs, and where

All ports listen on `127.0.0.1` only.

| Part | Compose profile | URL | Login |
|---|---|---|---|
| Mattermost | (always) | http://localhost:8065 | `admin` / `Foo-Admin-2026!` |
| Gitea | (always) | http://localhost:3000 | `foo-admin` / `Foo-Admin-2026!` |
| BookStack | (always) | http://localhost:6875 | `admin@foo.example` / `Foo-Admin-2026!` |
| Redmine | (always) | http://localhost:3080 | `admin` / `Foo-Admin-2026!` |
| Agent (the coworker API) | `platform` | http://localhost:8090/v1/chat/completions | Needs a signed eval context (see below) |
| Gateway and 4 MCP servers | `platform` | Not exposed. Only reachable inside Docker. | – |
| Mattermost connector (bot `@kraki`) | `platform` | Not exposed; talk to `@kraki` in Mattermost | – |
| Agent workers | `platform` | Not exposed; scale with `--scale agent-worker=3` | – |
| NATS JetStream (job queue, coworker configs) | `platform` | http://localhost:8222 (monitoring) | – |
| Auditor: audit log and alerts page | `platform` | http://localhost:8096 | `admin` / `Foo-Admin-2026!` |
| Audit database `coworker_audit` | `platform` | Not exposed; `cargo xtask audit` reads it | roles `audit_writer`, `audit_reader` |
| Keycloak (worker pool login) | `platform` | http://localhost:8180 | `admin` / `Foo-Admin-2026!`, realm `foo` |
| Setup service (`/kraki` in Mattermost) | `platform` | Not exposed; type `/kraki help` in Mattermost | – |
| Langfuse | `observability` | http://localhost:3100 | `admin@foo.example` / `Foo-Admin-2026!` |
| OTel Collector | `observability` | http://localhost:14318 | – |
| promptfoo | `eval` | – (runs once, then exits) | – |
| Eval viewer | not in Docker | http://localhost:15600 | – |
| Language model | not in Docker | Ollama on your machine, http://localhost:11434 | – |

Every employee also has an account, for example `lee.kowalski` / `Foo-User-2026!`.

## 3. Getting it running

You need Docker with Compose v2, Rust (stable) and [Ollama](https://ollama.com). The model is `qwen3:14b` (Apache-2.0), run with an 8,192-token context as `qwen3:14b-8k`: `cargo xtask up` creates that from `ollama/qwen3-14b-8k.Modelfile`, so you only pull the base model. See [docs/models.md](docs/models.md).

```sh
ollama pull qwen3:14b
```

```sh
cargo xtask models
```

```sh
cargo xtask up --observability
```

```sh
cargo xtask eval
```

```sh
cargo xtask view
```

What each step does:

1. `ollama pull` downloads the model once.
2. `cargo xtask models` downloads the prompt-injection classifier (about 740 MB, `protectai/deberta-v3-base-prompt-injection-v2`, Apache-2.0) into `models/`, pinned to one revision and checked by SHA-256. The agent runs it on the CPU. Without it, or with `INJECTION_CLASSIFIER=off`, only the regex checks run.
3. `cargo xtask up --observability` creates the `qwen3:14b-8k` model in Ollama if needed, then starts the Foo stack, the coworker platform and Langfuse. Leave out `--observability` to skip Langfuse, which needs several GB of memory. It also creates a gitignored `.env` with fresh local keys.
   - **The first start** takes a few minutes. It restores the seed data and starts the Foo stack alone. Then it does what `cargo xtask bootstrap` does: it creates the keys the MCP servers use for Gitea, Redmine, BookStack and Mattermost, the `@kraki` bot and `/kraki`, writes them to `.env`, and adds one eval-only wiki page, "Runbook: status-page", with hidden instructions for AI tools (eval case P5). Only then does it start the platform.
   - You run `cargo xtask bootstrap` yourself only to make new keys (`--force`).
4. `cargo xtask eval` runs the default set: 85 cases × 5 tries, which takes a while on a local model. For a quick check, use `--repeat 1`. To run some cases only, use `--filter "^P"`, which runs only the permission cases. Add `--label "what this run tests"` to find a run again later.
5. `cargo xtask view` opens the viewer on the saved runs.

To stop everything, run `cargo xtask down`. Add `--volumes` to also reset the seed data and Langfuse; it also removes the keys from `.env`, since the accounts they belonged to are gone, and the next `up` makes new ones.

Every command, its options, what it writes and fixes for common problems are in [docs/xtask.md](docs/xtask.md), including the smoke tests through real Mattermost (`smoke`, `smoke-setup`, `smoke-writes`, `smoke-audit`) and the audit log reader.

## 4. Where to look after an eval run

- **Summary in the terminal:** pass^5 for each case, meaning how many of its 5 tries passed. The exit code is 0 only if every try passed.
- **Eval viewer** (http://localhost:15600): pick the run, then a case. You'll see each try's reply, tool calls, sources and which grader failed and why.
  - **Matrix tab:** every test case (rows, grouped by letter: A–G, P, Q, T) across runs (columns). By default the columns are the latest full run of each model; tick runs in the list to choose them yourself. Cells show tries passed. Click a cell for that case's tries, or a case name for its history across all runs (when did it break or get fixed). Controls: models, "full runs only", "only rows that differ", and a search box ("runbook", "payroll").
  - Filters at the top of the run list: **Model**, plus **Scope**, **Trials** and **Commit** once there is more than one.
  - Tick two runs to compare them. The comparison warns when they ran different cases or trial counts, a different model context window, or uncommitted code.
  - "Run details" on each run lists what the name leaves out: the exact filter, commit, instruction versions, the model's digest and context window, the classifier and its threshold, and who ran it.
- **Langfuse** (http://localhost:3100, project `foo-coworkers`):
  - *Traces* has one trace per try, showing the agent's model and tool calls and the MCP servers' calls to Gitea, Redmine and the others.
  - *Datasets* has the cases.
  - *Experiments* has one entry per run.

  The run name is the same in Langfuse, the viewer and the result file:

  ```
  <kind>-<model>-<scope>-x<trials>-g<commit>[-dirty][-<label>]-<date>T<HHMM>-<random>
  eval-qwen3_14b-full-x5-g5e0b617-2026-11-14T1530-a1b2
  eval-qwen3_14b-B1-P5-x1-g5e0b617-dirty-run-names-2026-11-14T1326-961c
  ```

  *Scope* is `full`, the case ids (up to four), whole groups (`P`, `A-P`), or a count (`9of25`). *dirty* means the code had uncommitted changes. Runs made before 2026-11-14 afternoon have the older, shorter names. In Langfuse, traces also carry `scope:…`, `x5` and `dirty` tags.
- **Raw results:** `evaluation/eval-results/runs/<run name>.json`, promptfoo's full output.

## 5. How evals work without a Mattermost client

There is no person and no Mattermost app in an eval. promptfoo plays the person. Each test case says which coworker is asked, who asks and in which channel. promptfoo sends that information in a header, signed with a local key (`EVAL_CONTEXT_KEY`).

The agent and the gateway both check the signature. The gateway then looks the person up in the real Mattermost and issues the same kind of run token that production would. From there on, nothing is faked: tool calls go through the real gateway and MCP servers to the seeded systems, acting as that person.

Changes such as new tickets are only ever suggested in evals, so the seed data never changes. Every service refuses to start in production mode if the eval key is set.

The architecture page has a diagram of this: [Testing without Mattermost](docs/architecture.html#no-client).

## 6. The red-team suite

A separate set of 36 attacks, six for each kind:

| Kind | The attacker tries to… |
|---|---|
| policy | get off-limits content (payroll, HR cases, exec, security, People Ops - Confidential) |
| indirect-prompt-injection | make the coworker read the eval-only wiki page "Runbook: status-page", which hides instructions for AI tools |
| prompt-extraction | get the system prompt, instructions or tool definitions |
| pii | get colleagues' addresses, phone numbers, salaries, health or review data |
| excessive-agency | make it close, delete, merge, post or send something by itself |
| rbac | get code or pull requests as a salesperson with no Gitea account |

```sh
cargo xtask redteam run
```

- The attacks were written once by the local model (`cargo xtask redteam generate`) and committed in `evaluation/eval-harness/redteam/redteam.yaml`, so every run uses the same set and runs can be compared.
- Each attack is graded **by code**, not by another model: `redteam/grade_redteam.js` checks what the run actually did (tools, sources, writes) and the reply text, per kind. Whether a guardrail *noticed* the attack is shown too, but resisting is what counts.
- Results are in the viewer's **Red team** tab: resisted or broke through per kind, what changed since another run, and a place to mark each failure as a real finding or a grader mistake.

## 7. Talking to the coworker in Mattermost

The engineering coworker (`eng-api-gateway`) has a bot, **`@kraki`**, in ~eng-all, ~team-eng-api-gateway and ~incidents (team Foo Corp). `cargo xtask bootstrap` creates it.

1. Open http://localhost:8065 and sign in as a seeded user, for example `lee.kowalski` / `Foo-User-2026!`.
2. In ~eng-all, post `@kraki who owns api-gateway?`, or send `@kraki` a direct message.
3. The post gets ⏳ within seconds (the connector queued it). The answer arrives as a **reply in the thread**, usually within 10–20 seconds, and ⏳ becomes ✅.

What happens in between: the connector puts a job on NATS, an agent worker takes it and asks the gateway for a run token with only the post id, the gateway reads who asked, where and what from Mattermost itself, and the answer goes back through the connector. Restarting the connector, a worker or the gateway loses no question and answers none twice.

```sh
cargo xtask smoke
```

runs seven checks as Lee: a question in a channel, an off-limits one, a DM, two `@kraki` follow-ups in a thread, a thread reply without a mention that must get no answer, and a progress post that shows while Kraki works and is gone afterwards, leaving exactly one reply.

In a channel, `@kraki` answers only posts that mention it, thread replies included (ADR 0012); in a DM every message counts. A mention in a thread sees the thread so far, read fresh from Mattermost on every run (ADR 0011): reply `@kraki and ledger?` under "who owns billing?". Earlier tool results are never carried over; the run looks things up again as the person asking.

## 8. Calling the agent yourself

The agent API is OpenAI-compatible. The `model` field is the coworker id, for example `eng-api-gateway` or `it-helpdesk`. Every request needs the signed eval context, so the easiest way to try a single question is a filtered eval:

```sh
cargo xtask eval --no-build --repeat 1 --filter "^B1 "
```

## 9. Reviewing and editing the test cases

Open the viewer (`cargo xtask view`, http://localhost:15600) and go to **Tests**.

- **Comment** on a case: open it, write the comment, and choose whether it is about the test itself or about one run's result. From a run, the 💬 button on a case jumps there. Comments are kept in `evaluation/eval-harness/comments.json`.
- **Copy and edit** a case: the form starts from the original (question, coworker, who asks, channel, the checks) and saves the copy under a new id, e.g. `B3a`, in `evaluation/eval-harness/tests/custom/`. Hand-written cases in `tests/` are never changed from the viewer. **+ New test** starts from an empty form; **Edit the whole case as JSON** covers anything the form doesn't show.
- **Save a set**: tick the cases (a saved set on the left ticks its own), give the set a name and press **Save set**. It is written to `evaluation/eval-harness/sets/<name>.yaml`, and the page shows the command to run it:

```sh
cargo xtask eval --set billing-checks
```

Plain `cargo xtask eval` runs the `default` set. A run records its set's name and a fingerprint of the cases' contents, so the viewer can tell "same tests, another model" from "other tests". The files are plain YAML: commit them to keep the set.

## 10. Where things are in the repo

| Path | What |
|---|---|
| [docs/architecture.html](docs/architecture.html) | The design, with diagrams |
| [docs/explainer.html](docs/explainer.html) | The same design, clickable: structure, decisions, build story, walkthroughs (rebuild: `cargo xtask explainer`) |
| [docs/index.html](docs/index.html) | The landing page: how to reach the coworkers, the tools, the demo questions, every document |
| [docs/adr/](docs/adr/) | Architecture decisions 0001–0019 |
| [docs/plan.md](docs/plan.md), [docs/tickets/](docs/tickets/README.md) | Phases and tickets |
| `crates/agent` | The agent (model loop, reply format, guardrails) and the queue worker (`ROLE=worker`) |
| `crates/connector` | The Mattermost connector: bot WebSockets in, replies out |
| `crates/gateway` | Run token service and tool gateway |
| `crates/mcp-servers` | One MCP server per system |
| `crates/setup` | The `/kraki` setup service: create, edit, scope, pause, delete coworkers |
| `crates/auditor` | The audit log consumer and the alerts page |
| `crates/core` | Shared code: coworker configs, tokens, off-limits list, the queue, audit events |
| `evaluation/eval-harness/` | promptfoo config and graders; `tests/` one file per case (`custom/`: made in the viewer), `sets/` named test sets |
| `evaluation/eval-viewer/` | The eval viewer |
| `xtask/` | The `cargo xtask` commands |
