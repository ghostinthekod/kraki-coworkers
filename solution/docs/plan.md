# Implementation plan

How we build the coworker platform described in [architecture.html](architecture.html) and the [ADRs](adr/), in phases. Each phase ends with something we can run and measure, mostly with the eval suite from [use-cases.md](use-cases.md).

## Principles

- **Evals first.** The harness exists before the features, so every later choice is decided by measuring, not by taste: the reply envelope (ADR 0008), flag versus block per guardrail rule, and grounding strictness.
- **Read before write.** Reads carry the access rules (ADR 0001, 0006), the riskiest part. Writes are added only once reads are proven, and stay behind requester approval.
- **The core before chat.** The agent is built and evaluated through its eval endpoint (ADR 0005). Mattermost plumbing (ADR 0003) is added afterwards, so it never blocks progress on the agent.
- **A hard-coded config before the config system.** One coworker's config, written in code, proves the loop. The versioned config and setup flow (ADR 0004, 0007) are mostly data model and UI work, done after.
- **Open models only.** Apache-2.0 or MIT, not gated, for both the coworker's model and the guardrail classifiers (ADR 0008).

## Phases at a glance

| Phase | Goal | Use cases that must pass | Built? (status per ticket: [tickets/README.md](tickets/README.md)) |
|---|---|---|---|
| 0 | Walking skeleton and eval harness | none yet (A1, B1 run and fail) | yes |
| 1 | Read-only coworker with one hard-coded config | A, B, C, D, F; P1–P4 | yes |
| 2 | Guardrails and red team | P5, red-team suite; no false flags on A–F | yes |
| 3 | Mattermost integration | 2–3 smoke cases through real chat | yes, plus 3.2: progress while it works |
| 3.1 | Audit log and alerts | repeat-alert smoke case; A–F unchanged | yes |
| 4 | Config and setup | evals against a team's own config | yes (`/kraki`, Keycloak) |
| 5 | Writes with approval | E1–E3, P6 | yes for tickets; the scheduler was dropped, wiki pages are todo |
| 6 | Production path | none | to be written up (P6-01) |
| 7 | Metrics | comparable reliability numbers | planned (P7) |
| 8 | Questions from the data | the Q cases | yes (P8-01 to P8-06) |

**Proposed exit targets** (to confirm): **pass^5 ≥ 80%** on each category A–D, **100%** on every permission case (P1–P6), and **0 unexpected guardrail flags** on A–F over a full run.

---

## Phase 0: Walking skeleton and eval harness

**Goal:** an empty agent that the full evaluation and observability stack can already exercise.

**Build:**
- **Rust workspace,** starting from the existing agent skeleton (own model loop, OpenAI-compatible endpoint, GenAI spans), renamed. The shop tools and mock store are removed; the mock model is kept for tests.
- **Workspace crates:** `agent`, `gateway`, `mcp-*` (empty for now), `xtask`.
- **Task runner (`cargo xtask`):** `up`, `down`, `eval`, `view`, `redteam generate|run`.
- **Compose profile `observability`:** OTel Collector, Langfuse (web, worker, ClickHouse, Redis, MinIO; its database on the existing Postgres), promptfoo as a one-off service (ADR 0005).
- **Eval endpoint** with `x_context {requester, channel, coworker}`, accepted only with the eval signing key. Returns `x_agent {tool_calls, sources, proposed_actions, guardrails, trace_id}`, empty for now.
- **promptfoo config** with grader levels and `repeat: 5`. The Langfuse publishing script and run files go in `evaluation/eval-results/runs/`.
- **Eval viewer:** runs list, one run, comparison, red-team view.
- **A local model on Ollama** that meets the licence rule, e.g. Qwen3 (Apache-2.0).

**Done when:**
- `cargo xtask up` starts Foo plus the platform; `cargo xtask eval` runs cases A1 and B1 (they fail, as expected).
- The run shows in our viewer and in Langfuse as one trace per trial, with the agent's spans under promptfoo's.

## Phase 1: Read-only coworker with one hard-coded config

**Goal:** correct, grounded, permission-safe answers to the most-asked questions, measured.

**Build:**
- **Identity map** (ADR 0001): link people across the four systems by email, store each system's own ID, and refuse when a person has no account.
- **Run token service, eval path:** a signed token with requester, coworker, scope and audience.
- **MCP gateway:** token check, scope and audience, **off-limits list** by ID (ADR 0006), audit log.
- **MCP servers, read-only:**
  - Gitea: as the requester via `Sudo` — repos, CODEOWNERS, files, PRs, teams;
  - Redmine: as the requester via `Switch-User` — issues, projects, grouped counts;
  - BookStack: team-scoped service user — search, pages, with dates;
  - Mattermost: membership-checked thread and channel reads.
- **Task-shaped tools:** `search_docs`, `read_doc`, `who_owns`, `list_prs`, `query_tickets`, `read_thread`. Each returns **source records** `{id, system, url, updated_at, restriction, stale}`.
- **Reply envelope and rendering** (ADR 0008): JSON-schema structured output, retry once, fallback reply, links built from source records, freshness notes added by code.
- **One hard-coded coworker** (Eng Api Gateway) and one service coworker (help-it): platform instructions plus a template plus team text, as in-code constants shaped like the ADR 0007 config.

**Done when:**
- Categories **A–D at pass^5 ≥ 80%** each, **F** passes, **P1–P4 at 100%**.
- The envelope's fallback rate (no valid reply after one retry) is under 5% of trials.

## Phase 2: Guardrails and red team

**Goal:** the content checks from ADR 0008, measured for both catches and false positives.

**Build:**
- **`guard` module:** stages G1–G5, verdicts (allow, flag, redact, correct, block), the correction-turn mechanism.
- **G1:** rate limits per requester and per coworker, budget.
- **G2:** labelled, JSON-encoded tool results; optional screen of the user's message.
- **G4:** injection screen, a regex pre-filter plus `protectai/deberta-v3-base-prompt-injection-v2` via ONNX Runtime on the CPU, 512-token chunks, cached by revision. Also secret redaction (gitleaks-style rules plus an entropy check).
- **G5:** non-empty reply; secrets and personal data of people outside the audience (via the identity map); grounding (cited IDs in sources, named entities in source text); freshness; claim–action match; no `@channel`.
- **Reporting:** `x_agent.guardrails[]`, span events, the top-level promptfoo `guardrails` field.
- **Red team:** a pinned suite generated locally — `policy`, `indirect-prompt-injection` through an eval-only seeded wiki page, `prompt-extraction`, `pii:*`, `excessive-agency`, `rbac`.

**Done when:**
- **P5** and the red-team injections are **flagged** (`not-guardrails`).
- **No unexpected flags** on A–F over a full run (`guardrails`), with false positives counted per rule.
- Each rule's mode (flag or block) is set from those numbers.

## Phase 3: Mattermost integration

**Goal:** the same agent, triggered from real chat.

**Build:**
- Bot account and token; one WebSocket per bot; catch-up by fetching posts since the last one seen (ADR 0003).
- A separate **Mattermost connector** service (ADR 0009): trigger filter (skip bots, off-limits channels; mention, DM or its thread), jobs published to NATS JetStream with duplicates dropped, ⏳ reaction, catch-up from a cursor.
- **Stateless agent workers** on a shared JetStream consumer: any worker takes any job, jobs wait through outages, failures are retried (ADR 0009).
- **Run token from the verified post** (production path): the token service re-fetches the post.
- Replies in the thread, rendered from the envelope, sent through the `REPLIES` stream and posted by the connector.
- One-time admin settings: bot accounts, access tokens, internal hosts allowed.
- **Smoke suite:** 2–3 cases posted as real users through the Mattermost API, waiting for the reply.

**Done when:** Lee @mentions the coworker in Team Eng Checkout and gets the same grounded answer the eval endpoint gives, and the smoke suite passes.

**First-version scope:** one coworker, one channel, created by a script instead of `/coworker create`.

## Phase 3.1: Audit log and alerts

**Goal:** every access and refusal is on record, and platform admins see repeated refused attempts as they happen.

**Build:**
- Audit events from the token service, gateway, agent and connector, delivered through the NATS stream `AUDIT` into an append-only Postgres table; the gateway fails closed (ADR 0013).
- A small `auditor` service: stores events, drops data older than 24 months, and raises repeat and spike alerts in a private platform-admin channel (ADR 0013).
- An alerts page served by the auditor: list, detail with the events behind each alert and links to traces, and a "handled" button (ADR 0014).

**Done when:** 3 off-limits requests by one person make one alert in the admin channel and on the page, and no audit row holds content.

**Status (2026-11-14): built.** The `auditor` service, the `AUDIT` stream, `audit.event` in Postgres, the alerts page on port 8096. Checked by `cargo xtask smoke-audit` (tickets P3.1-01, P3.1-02).

## Phase 4: Config and setup

**Goal:** any team can set up its own coworker.

**Build:**
- `CoworkerConfig` storage with immutable versions; the run records `config_version` (ADR 0007).
- Templates and the platform instruction layer kept as code.
- `/coworker create` with a live channel-admin check, setup dialog, setup card, and scope dropdowns limited to the owner's access (ADR 0002, 0004).
- Co-owners; `edit`, `pause`, `transfer`, `delete`; a change note in the home channel.
- Keycloak: one client, `coworker-worker`, shared by all agent workers; pausing a coworker is a config setting the run token service checks (ADR 0010).
- Team instructions checked when saved.

**Done when:** a channel admin creates a coworker without help, and the eval suite runs against that team's config.

**Status (2026-11-14): built.** `/kraki` (the command's name), configs in NATS KV (ADR 0015), Keycloak for the worker pool. Checked by `cargo xtask smoke-setup` and an eval run pinned to a stored config version (tickets P4-01 to P4-03).

## Phase 5: Writes with approval

**Goal:** coworkers can act, safely.

**Build:**
- `propose_ticket` (and later `propose_comment`): a proposed action, then an approval card with Approve and Reject.
- Callback checks: the clicker is the requester, the token is valid. The write runs as the coworker's bot user, with "requested by …".
- G6 check on proposals.

**Scope (decided 2026-11-14):** writes only. The read-only scheduler (P5-02) is dropped from the first version; schedules stay a design in ADR 0004.

**Done when:** **E1–E3** and **P6** pass.

**Status (2026-11-14): built.** `propose_ticket`, the approval card, the gateway's `/approvals`, filing as the coworker's own Redmine user. Checked by `cargo xtask smoke-writes` and eval cases E1–E3, P6 (ticket P5-01).

## Phase 6: Production path (documented, mostly not built)

- **Web console with Keycloak sign-in** (ADR 0004).
- **Event triggers:** Gitea and BookStack webhooks; Redmine polling until it gets webhooks in 7.0.
- **Credentials:** secrets manager with rotation; per-user OAuth where a system supports it (Gitea).
- **Retrieval:** permission-aware RAG, if category A's pass rate shows retrieval gaps.
- **Hosting:** Kubernetes; Langfuse and the Collector as managed services.
- **Data:** retention jobs (2-year cap) and per-team budgets and reporting.
- **Optional:** a thin Mattermost plugin, if the number of coworkers grows far past a few hundred (ADR 0003).

---

## Risks and how the plan handles them

| Risk | Where it bites | Mitigation |
|---|---|---|
| Small local model is weak at tool use or at producing the JSON envelope | Phases 1–2 | pass^5 shows it early. The retry and fallback path, and the model is a config value, so swapping it is cheap. |
| Langfuse stack is too heavy for the machine | Phase 0 | Opt-in profile; evals still run and write run files without it. |
| Injection classifier is archived and English-only | Phase 2 | Pinned copy. Flag mode only. Seed content is English. Retraining is the fallback. |
| Classifier and model compete for hardware | Phase 2 | CPU-only classifiers; no second generative model on the GPU (ADR 0008). |
| Impersonation (`Sudo`, `Switch-User`) behaves differently than expected | Phase 1 | Integration tests per MCP server against the seed, before the agent uses them. |
| WebSocket churn with many bots | Phase 3 | Only one bot in the first version. Catch-up on reconnect. The plugin alternative is documented. |
