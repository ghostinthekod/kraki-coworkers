---
status: accepted
---

# Service crates grouped by job, one lint policy

ADR 0017 split the agent crate into layers. The other services (gateway, connector, MCP servers, setup, auditor) and xtask had the same problems on a smaller scale. A two-axis review on 2026-11-15, against `docs/research/agent-code-review.md`, the ADRs and the tickets, found:

- handlers of 80 to 116 lines that did authentication, checks, auditing, the call and logging in one body;
- a 649-line `main.rs` in the connector, an 853-line `commands.rs` in setup, a 763-line `main.rs` in xtask;
- environment variables read all over each crate;
- string statuses and errors where callers decide something (job state, proposal status, the gateway's errors);
- the same lease, date and settings helpers copied between crates.

They don't need the agent's layers: each is one adapter-heavy service of 1,000 to 1,700 lines with little domain logic. We decided:

**Each service crate is grouped by job, one module per job.** Examples:

- `gateway/src/{tools/, tokens/, approvals/, servers.rs}`;
- `connector/src/{intake, catch_up, replies, progress, bots, filter, mattermost}.rs`;
- `mcp-servers/src/{gitea/, redmine/, mattermost/, bookstack.rs}`;
- `setup/src/commands/{create, edit, scope, lifecycle, read, save, permissions}.rs`.

## Rules that come with it

- **One responsibility per function.** A block inside a function that a comment separates from the rest is its own function, and the comment becomes its doc comment. The bodies of `async move` blocks and multi-line closures are named functions. `clippy::too_many_lines` warns above 60 lines (`clippy.toml`). Data tables (tool definitions, seeds) are the exception.
- **Each binary reads the environment only in its `settings.rs`** (xtask too: the process environment and `.env`). Core reads nothing itself: the NATS URL, the worker pool's size, the run token and eval keys and the telemetry settings are parameters. Each `settings.rs` reads them through `coworker_core::env` (`Platform` for what every service reads the same way). The OpenTelemetry SDK still reads its own standard variables (`OTEL_RESOURCE_ATTRIBUTES`, `OTEL_BSP_*`), as the OTel spec defines.
- **Typed where a caller decides.** Typed values:
  - `JobState`, still stored as the same strings;
  - `ProposalStatus`;
  - `GatewayError` in the agent;
  - `LoginError` and `Unauthorized` in the gateway;
  - `JobSource` and a typed `Post` in the connector.

  Early refusals use `Result<T, T>` (tools, proposals) or a small `Stop` enum (setup commands) with `?`.
- **Shared code lives once in core:**
  - `coworker_core::lease`, the connector's and the auditor's single active instance;
  - `coworker_core::dates`, day and age;
  - `coworker_core::env`.
- **Unit tests stay next to the code they test**, as the Rust Book does: they can test private items, and most of these crates are binaries with no library for a `tests/` folder to use. A test module of 150 lines or more moves to a sibling file (`#[cfg(test)] mod tests;` and `<module>/tests.rs`); smaller ones stay inline. The agent's layering test treats `tests.rs` files as test code.
- **One lint policy:** `[workspace.lints]` in the root `Cargo.toml` (no `unsafe`, no `dbg!`/`todo!`, long functions), inherited by every member.

## Behaviour changes made with it

The review also checked behaviour against the ADRs. These changes are deliberate:

- **A run over its time limit is a failure, not an outage.** A model *call* that times out is still unavailable (ADR 0009). A question that always runs too long now gets the fallback reply after `MAX_FAILURES`, instead of coming back until it expires and pausing the worker each time.
- **The worker enforces G1 too** (ADR 0008; before, only the eval API did), and writes `intake_refused` audit events. **It counts a job once:** the job's status records that G1 counted it (`admitted`), so a job sent back after an outage isn't counted again (it can't be refused for it, or put its asker into the repeat-offender cooldown), and a try that failed before G1 doesn't skip it.
- **Bare URLs in answers are checked (new).** Before, only Markdown links were removed. Now a bare URL stays only if it is a source's own address (ADR 0008: "every URL in the reply must be a source the run read"): a fragment or a trailing slash still counts; another query or a page under the source's address doesn't. A removed URL is recorded as the new verdict `unsourced_link` in `x_agent.guardrails` and the audit log.
- **A coworker's daily token budget (new config field `limits.daily_tokens`)** can only lower the platform's (`DAILY_TOKENS_PER_COWORKER`), like every other limit (ADR 0007); 0 is refused when saved.
- **A job status that can't be read is no longer taken as "no status"** when the store is down. Three places now act on the error instead:
  - the connector doesn't write a status it couldn't read;
  - it holds a reply rather than risk posting it twice;
  - the worker sends the job back (NAK).

  A stored value that can't be *parsed* (including a state name this version doesn't know) is logged and read as "none", as before: retrying wouldn't fix it.
- **More model errors count as outages:** a 429 (rate-limited) and a 504 (gateway timeout) join "unreachable, timeout, 502/503" (ADR 0009). They say the model is overloaded, not that the question is broken.
- **The token service's reply is typed.** A 200 without a token or a question is a counted failure; before, the run went ahead with an empty token. A gateway that answers with something other than JSON gets the "can't be reached" message.
- **Proposal status is an enum** with the same strings as before; an unknown status in the store can't be read (every stored status is one of the six).
- **The eval API's errors are typed and say less.**
  - A model outage, the config store or the audit log being down is a 503 with Retry-After.
  - The gateway being unreachable is a 502 without its address.
  - A gateway refusal keeps its own message.
  - `/v1/models` returns 503 instead of an empty list when the configs can't be read.
- **Stricter start-up:** a bad number, an unknown `ROLE` or a missing `LLM_MODE` stops the agent at start (ADR 0017).
- **Guard verdicts of failed runs are audited too** (ADR 0013: every verdict that isn't "allow").

## Considered options

- **Clean-architecture layers in every crate, like the agent.** Rejected: these services have almost no domain logic, so the layers would be mostly empty folders.
- **Leave the services flat and only fix the findings.** Rejected: the findings came from files that did several jobs. A flat folder of one-job files is what we chose.

## Consequences

- No service function is over 60 lines. The largest are the tool-definition lists (data).
- The smoke suites (54 checks) and the unit tests pass unchanged, apart from the tests for the behaviour changes above.
- `docs/explainer/src/model.c4`, `docs/nats.html` and `docs/agent-prompts.html` link the new file paths.
