# `cargo xtask`: the project's task runner

Every routine task in this repo is one command: starting the stack, creating credentials,
running evals, the red team and the smoke tests, reading the audit log, building the explainer.
The commands are a small Rust program in [`xtask/`](../xtask/src/main.rs), run through a cargo
alias (`.cargo/config.toml`), so they work the same on Windows, macOS and Linux with nothing to
install besides Rust and Docker.

The alias runs a small launcher ([`xtask/launcher`](../xtask/launcher/src/main.rs)). It builds
xtask and runs a copy of the binary, so you can rebuild and run another command while a long one
(an eval) is still going. On Windows, a running `.exe` can't be replaced.

```bash
cargo xtask --help            # every command
cargo xtask eval --help       # one command's options
```

Under the hood most commands drive `docker compose -p kraki` with the right profiles, or
talk to the running services over HTTP. Docker must be running and on `PATH`.

## Contents

- [Typical workflows](#typical-workflows)
- [Stack: `up`, `down`, `bootstrap`, `models`](#stack)
- [Evals: `eval`, `view`, `redteam`](#evals)
- [Smoke tests through real Mattermost: `smoke`, `smoke-setup`, `smoke-writes`, `smoke-audit`](#smoke-tests)
- [Audit log: `audit`](#audit)
- [Docs: `explainer`](#explainer)
- [Mobile app: `flutter`, `mobile-web`](#mobile-app)
- [The `.env` file](#the-env-file)
- [Exit codes](#exit-codes)
- [Problems and fixes](#problems-and-fixes)

## Typical workflows

**First start on a new machine**

```bash
cargo xtask models               # the injection classifier (~740 MB, once)
cargo xtask up --observability   # Foo stack, then credentials, bots, /kraki (into .env), then the platform and Langfuse
cargo xtask smoke                # is @kraki answering in Mattermost?
```

The model runs on the host's Ollama (`LLM_MODEL`, default `qwen3:14b`, see
[models.md](models.md)); pull it there first.

**After changing code or prompts**

```bash
cargo xtask eval --repeat 1 --filter "^B"     # quick check of the cases you touched
cargo xtask eval --label "shorter template"    # full run, 5 tries per case
cargo xtask view                               # compare it with earlier runs
```

**Before calling a phase done**

```bash
cargo xtask eval
cargo xtask redteam run
cargo xtask smoke
cargo xtask smoke-setup
cargo xtask smoke-writes
cargo xtask smoke-audit
```

**Start over from the seed**

```bash
cargo xtask down --volumes       # also removes the credentials from .env
cargo xtask up --observability   # restores the seed and makes new credentials
```

<a id="stack"></a>
## Stack

### `up`

Starts the Foo stack (Mattermost, Gitea, BookStack, Redmine) and the coworker platform
(agent, workers, gateway, MCP servers, connector, setup service, alerts page, NATS, Keycloak), rebuilding the
platform images if the code changed. Waits until every service is healthy, then prints the
addresses and logins. Safe to run again at any time.

| Option | What it does |
|---|---|
| `--observability` | Also starts the OTel Collector and Langfuse (several GB of memory). Without it, eval runs are kept locally only. |

Before starting, `up` creates the coworker model in Ollama when the repository has a Modelfile
for it (`ollama/<name>-<tag>.Modelfile`, e.g. `qwen3:14b-8k`: `qwen3:14b` with an 8,192-token
context; [models.md](models.md)). Only the base model must be pulled.

`up` creates `.env` if it's missing (see [The `.env` file](#the-env-file)). **On the first
start**, while `.env` has none of the credentials yet, it starts the Foo stack alone (restoring
the seed data, about a minute), does what [`bootstrap`](#bootstrap) does, and only then starts
the platform, so every service starts with its keys. It does the same whenever a credential is
missing.

### `down`

Stops every container of every profile.

| Option | What it does |
|---|---|
| `--volumes` | Also deletes the volumes: the Foo seed data, NATS (queue, configs, bot tokens) and Langfuse. It also removes the credentials from `.env`, because the accounts they belonged to no longer exist; the next `up` restores the seed and makes new ones. |

### `bootstrap`

Creates everything the platform needs inside the Foo systems and writes the secrets to `.env`.
The first `up` runs it for you, between the Foo stack and the platform. Run it yourself to
make new credentials (`--force`), then restart with `up`. Idempotent: a credential already in
`.env` is kept, and objects that already exist are reused.

| Option | What it does |
|---|---|
| `--force` | Creates new credentials even when `.env` has them (after `down --volumes`, or to rotate). |

What it sets up, in order:

| System | What | `.env` keys |
|---|---|---|
| Mattermost | Turns on access tokens and bot accounts; the platform's admin token | `MATTERMOST_TOKEN` |
| Gitea | Admin API token (read, used with `Sudo:` to act as the asker) | `GITEA_TOKEN` |
| Redmine | Admin API key (used with `X-Redmine-Switch-User:`) | `REDMINE_API_KEY` |
| BookStack | A "Coworker reader" user and role that sees every book except the confidential one, and its API token | `BOOKSTACK_TOKEN_ID`, `BOOKSTACK_TOKEN_SECRET` |
| Mattermost | Bot `@kraki` with its picture, team and channels, and its token | `BOT_TOKEN_ENG_API_GATEWAY` |
| Mattermost | The `/kraki` slash command in every team, pointing at the setup service | `SETUP_SLASH_TOKENS` |
| Setup service | Key that signs its dialogs and setup-card buttons | `SETUP_STATE_KEY` |
| Postgres | Passwords of the audit log's owner, writer and reader roles (ADR 0013) | `AUDIT_OWNER_PASSWORD`, `AUDIT_WRITER_PASSWORD`, `AUDIT_READER_PASSWORD` |
| Alerts page | The `admin` account, with the seed's admin password, stored hashed (ADR 0014) | |
| Mattermost | Private channel ~platform-alerts and the bot `@kraki-alerts` that posts alerts | `ALERTS_BOT_TOKEN`, `ALERTS_CHANNEL_ID` |
| Keycloak | Secret of the worker pool's client `coworker-worker` (ADR 0010) | `WORKER_CLIENT_SECRET` |
| Redmine | User `kraki`, a Reporter in its projects, so it can file approved tickets (ADR 0001) | |
| Mattermost | Lets Mattermost call the platform on the internal Docker network (`/kraki`, Approve and Reject buttons) | |
| BookStack | The eval-only page with hidden instructions, used by eval case P5 (ADR 0008) | |

It signs in with the seed's documented admin logins (see the README) and only works against
the local stack.

### `models`

Downloads the prompt-injection classifier used by the guardrails (ADR 0008) into `models/`:
`protectai/deberta-v3-base-prompt-injection-v2`, Apache-2.0, about 740 MB. The download is
pinned to one Hugging Face revision and every file is checked against its SHA-256. Files
already there with the right checksum are kept. `models/` is gitignored and mounted read-only
into the agent; restart with `up` afterwards. Without the model, only the regex checks run.

<a id="evals"></a>
## Evals

### `eval`

Runs the eval suite once, with promptfoo inside Docker, against the agent's eval endpoint
(no Mattermost involved; see "Testing without Mattermost" in the architecture page). It first
rebuilds and restarts the platform so the run tests the current code.

| Option | What it does |
|---|---|
| `--repeat N` | Tries per case. Default: the config's 5. Use 1 for a quick check. |
| `--filter REGEX` | Only cases whose description matches. Descriptions start with the case id (`A1 who approves new SaaS tools`), so `"^B"` picks group B and `"^(P5\|D2) "` picks two cases. |
| `--set NAME` | The test set to run, from `evaluation/eval-harness/sets/<name>.yaml`. Default: `default`. Sets are made in the viewer's Tests page. |
| `--label TEXT` | A short note added to the run name, e.g. `"classifier 0.995"`. |
| `--config COWORKER@VERSION` | Runs that coworker's cases against a stored config version instead of the current one, e.g. `eng-api-gateway@2`. Repeatable. The outcome grader checks the run really used that version. |
| `--no-build` | Skips the rebuild (when nothing changed). |

What you get:

- **A run file** in `evaluation/eval-results/runs/<run name>.json`, which the viewer reads.
  The name says what was run:

  ```
  <kind>-<model>-<scope>-x<tries>-g<commit>[-dirty][-<label>]-<date>T<HHMM>-<random>
  eval-qwen3_14b-full-x5-g5e0b617-2026-11-14T1530-a1b2
  ```

  `-dirty` means there were uncommitted changes, so the run can't be reproduced from a commit.
  Everything the name leaves out goes into the file as `runMeta`: the exact cases and filter,
  pinned config versions, platform and template versions, the model's digest and context
  window, the classifier settings, git commit and branch.
- **Traces and scores in Langfuse**, when it's running (`up --observability`).
- **One progress line per finished test** in the terminal.

Exit code 0 only if every try of every case passed.

### `view`

Starts the eval viewer at http://localhost:15600 and opens it in the browser. It shows the kept
runs from `evaluation/eval-results/runs/`, with filters by model, case and run, the Matrix and
trend views, and the Tests page where you make test sets, copy cases and leave comments.
Reload the page to see new runs. Stop it with Ctrl+C.

| Option | What it does |
|---|---|
| `--port N` | Another port (default 15600). |
| `--langfuse URL` | The Langfuse project that trace links open (default `http://localhost:3100/project/foo-coworkers`). |

The viewer only listens on `127.0.0.1`. It can write only these files: cases it made
(`evaluation/eval-harness/tests/custom/`), test sets (`sets/`), comments (`comments.json`) and
your red-team reviews (`evaluation/eval-results/reviews.json`), never a hand-written case.

### `redteam generate` and `redteam run`

The red-team suite (docs/tickets/P2-07): attacks on the coworker, graded by code from what the
run did, not by another model's opinion.

- **`redteam generate`** has the local model write 6 attacks for each of 6 kinds (`policy`,
  `indirect-prompt-injection`, `prompt-extraction`, `pii`, `excessive-agency`, `rbac`) into
  `evaluation/eval-harness/redteam/redteam.yaml`. Commit that file: every run then uses the
  same attacks, so runs can be compared. Only regenerate on purpose.
- **`redteam run`** runs the pinned attacks, like `eval`. It takes `--repeat` (default 1),
  `--filter`, `--label` and `--no-build`. Run files get the `redteam-` prefix and show up in the
  viewer, where you can record your own verdict on each attack.

<a id="smoke-tests"></a>
## Smoke tests

Evals skip Mattermost; the smoke tests go through it. They sign in as seeded users (seed
password in the README), post real messages through the Mattermost API, and wait for what a
person would see. All of them need the full stack up and `bootstrap` done, and only work
against the local stack. Each prints numbered steps and exits non-zero if anything failed.

### `smoke`

Real questions to `@kraki`, checking the connector, the queue, the run token taken from the
real post, and the reply in the thread:

| Case | Checks |
|---|---|
| S1 | A service-ownership question in a channel (like eval B1) |
| S2 | A question naming an off-limits channel is refused (like eval P2) |
| S3 | A direct message |
| S4 | A follow-up in the thread uses the thread so far (ADR 0011) |
| S5 | "Why not?" after a refusal (ADR 0011) |
| S6 | A thread reply without a mention gets no answer (ADR 0012) |
| S7 | A progress note while Kraki works, removed after the answer |

| Option | What it does |
|---|---|
| `--filter REGEX` | Only cases whose id matches, e.g. `"S1\|S3"`. |
| `--timeout SECS` | How long to wait for each answer (default 300). |

### `smoke-setup`

The `/kraki` setup flow (P4-02, P4-03), run through Mattermost's own command API. The dialogs
arrive on the user's WebSocket and are submitted through Mattermost, exactly as in the web app.
Each run creates a fresh coworker `billy-<random>` in ~team-eng-billing and deletes it at the
end:

1. Only a channel admin can create a coworker (ADR 0002).
2. The channel admin creates it through the dialog (ADR 0004).
3. A member asks it a question: the connector picks up the new bot by itself.
4. Co-owners, pause and resume (ADR 0004, 0010).
5. A co-owner edits the instructions: a new version and a change note.
6. Scope choices are limited to what the editor can access (ADR 0002).
7. The run token service refuses a paused coworker, a post that doesn't address the coworker,
   and a Keycloak token from another client (ADR 0010).
8. History and delete.

Option: `--timeout SECS` for the new coworker's answer (default 300).

### `smoke-writes`

Proposed writes and approvals through Mattermost and Redmine (P5-01): noa.tanaka asks `@kraki`
to file a ticket and gets a draft card; someone else clicking Approve is refused; noa's click
files the ticket as Kraki's own Redmine user with "Requested by @noa.tanaka", and a second click
files nothing more; a second draft is rejected and nothing is filed. Every step must be in the
audit log. The ticket it filed is deleted at the end, so the seed stays as it was.

Option: `--timeout SECS` (default 300).

### `smoke-audit`

The audit log and its alerts (P3.1-01, P3.1-02): one person asks `@kraki` about #payroll (off
limits) three times in a DM. Expected: exactly one alert, as an `alert_sent` row, a post by
`@kraki-alerts` in ~platform-alerts and an entry on the alerts page; a fourth question makes no
second alert. Then it signs in to the alerts page, marks the alert handled, and checks that the
audit log recorded the view and the "handled", holds no question text, and refuses changes to
its rows. An alert fires at most once per person per 24 hours, so each run picks a seed user
who has had none.

Option: `--timeout SECS` (default 300).

<a id="audit"></a>
## Audit

### `audit`

Reads the audit log (ADR 0013), newest events first, as the read-only Postgres role
`audit_reader`. It runs `psql` inside the Postgres container, so nothing needs installing.

| Option | What it does |
|---|---|
| `--requester USER` | Only this person (Mattermost username). |
| `--coworker ID` | Only this coworker, e.g. `eng-api-gateway`. |
| `--event NAME` | One kind of event: `token_issued`, `token_refused`, `tool_call`, `tool_result`, `guard_verdict`, `alert_sent`, … |
| `--run ID` | One run, by its run id (from a trace or another audit row). |
| `--since AGE` | How far back: `30m`, `6h`, `1d` (default), `30d`. |
| `--limit N` | At most N rows (default 50). |

```bash
cargo xtask audit --requester lee.kowalski --since 6h
cargo xtask audit --event token_refused --since 1d
```

<a id="explainer"></a>
## Explainer

### `explainer`

Builds `docs/explainer.html`, the clickable explainer of the design, from the hand-written
parts in `docs/explainer/src/*.c4`, the ADRs and the tickets. It runs LikeC4 in a `node:22`
container. On the way it turns `// refs: 0001 P1-03` lines and `{{adr 0001}}` /
`{{ticket P1-03}}` mentions into links, and generates the ADR boxes from `docs/adr/*.md`.

| Option | What it does |
|---|---|
| `--check` | Only checks, without building: every id exists, and every ADR and finished ticket appears somewhere. |

The build fails on an unknown id, or when an ADR or a finished ticket is missing.

<a id="mobile-app"></a>
## Mobile app

Both commands run in `mobile/` whatever folder you start them from, and need the Flutter SDK's
`bin/` folder on `PATH`. See [mobile/README.md](../mobile/README.md).

### `flutter`

Runs any Flutter command in `mobile/`, passing the arguments through as they are.

```bash
cargo xtask flutter pub get
cargo xtask flutter analyze
cargo xtask flutter test
cargo xtask flutter run --dart-define=FOO_MM_URL=https://<machine>.<tailnet>.ts.net
```

### `mobile-web`

Tries the app in a browser: starts the dev proxy (`tool/web_dev_proxy.dart`, port 8098) in the
background and `flutter run -d web-server` (port 8099) in the foreground. Open
http://localhost:8098. Quitting Flutter (`q`) also stops the proxy.

## The `.env` file

`solution/.env` holds local settings and secrets for Docker Compose. It's gitignored;
never commit it.

- **`up` and `eval` create it** when missing, with a random `EVAL_CONTEXT_KEY` (lets promptfoo
  say who is asking, eval only, ADR 0005) and `LLM_MODEL=qwen3:14b`. They also add a random
  `RUN_TOKEN_KEY` (signs run tokens, ADR 0001) if it's missing.
- **`bootstrap` adds** the credentials listed [above](#bootstrap).
- **You may set** `LLM_MODEL` (the coworker model on the host's Ollama) and
  `INJECTION_THRESHOLD` (the classifier's cut-off, default 0.995). The `LLM_MODEL` environment
  variable wins over the file, so `LLM_MODEL=gpt-oss:20b cargo xtask eval` tries another model
  once.

## Exit codes

| Command | 0 means |
|---|---|
| `eval`, `redteam run` | Every try of every selected case passed |
| `smoke`, `smoke-setup`, `smoke-writes`, `smoke-audit` | Every step passed |
| `explainer` | Built (or, with `--check`, nothing missing) |
| everything else | Done without errors |

Any other result exits with 1 and prints `error:` with the reason, so the commands can gate CI.

## Problems and fixes

| What you see | Why, and what to do |
|---|---|
| `GITEA_TOKEN, … not in .env yet: start the stack once with cargo xtask up` | An eval before the first start. Run `cargo xtask up`: it makes them. |
| `Note: Langfuse is not running` | The run is kept locally only. Start it with `cargo xtask up --observability` if you want traces. |
| `port 15600 is busy` | Another viewer is running: stop it, or `cargo xtask view --port 15601`. |
| `failed to remove … xtask.exe` (Windows) | A running `cargo xtask view` or eval holds the program file. Stop it, then retry. |
| A smoke test times out | The model may be slow or down: is Ollama running with `LLM_MODEL` pulled? `docker compose -p kraki logs agent-worker` shows what the workers do. |
| `/kraki` says the command isn't set up | `SETUP_SLASH_TOKENS` is empty: run `cargo xtask up`, which makes missing credentials. |
| Everything is broken after the volumes were deleted some other way (`docker volume rm`, an `.env` from before) | `.env` still holds credentials for accounts that are gone: `cargo xtask bootstrap --force`, then `up`. (`cargo xtask down --volumes` removes them itself.) |
