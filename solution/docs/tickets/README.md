# Tickets

One file per ticket, grouped by the phases in [plan.md](../plan.md). Status lives in each file (todo, doing, done) and in this table.

## Phase 0: Walking skeleton and eval harness

| Ticket | Title | Depends on | Status |
|---|---|---|---|
| [P0-01](P0-01-rust-workspace.md) | Rust workspace from the agent skeleton | - | done |
| [P0-02](P0-02-local-model.md) | Openly licensed local model on Ollama | P0-01 | done |
| [P0-03](P0-03-eval-endpoint.md) | Eval endpoint: signed eval context and x_agent report | P0-01 | done |
| [P0-04](P0-04-observability-profile.md) | Observability profile: OTel Collector and Langfuse in Compose | - | done |
| [P0-05](P0-05-promptfoo-suite.md) | promptfoo suite, first cases, run files and Langfuse publishing | P0-03, P0-04 | done |
| [P0-06](P0-06-eval-viewer.md) | Eval viewer | P0-05 | done |
| [P0-07](P0-07-xtask.md) | Task runner: cargo xtask up, down, eval, view, redteam | P0-01, P0-04, P0-05, P0-06 | done |

## Phase 1: Read-only coworker

| Ticket | Title | Depends on | Status |
|---|---|---|---|
| [P1-01](P1-01-identity-map.md) | Identity map | P0-01 | done |
| [P1-02](P1-02-run-token-service.md) | Run token service (eval path) | P0-03, P1-01 | done |
| [P1-03](P1-03-mcp-gateway.md) | MCP gateway | P1-02 | done |
| [P1-04](P1-04-gitea-mcp.md) | Gitea MCP server (read) | P1-03 | done |
| [P1-05](P1-05-redmine-mcp.md) | Redmine MCP server (read) | P1-03 | done |
| [P1-06](P1-06-bookstack-mcp.md) | BookStack MCP server (read) | P1-03 | done |
| [P1-07](P1-07-mattermost-mcp.md) | Mattermost MCP server (read) | P1-03 | done |
| [P1-08](P1-08-tools-and-sources.md) | Task-shaped tools and source records | P1-04, P1-05, P1-06, P1-07 | done |
| [P1-09](P1-09-reply-envelope.md) | Reply envelope and message rendering | P1-08, P0-02 | done |
| [P1-10](P1-10-first-coworkers-and-cases.md) | Hard-coded coworkers and the phase 1 eval cases | P1-09, P0-05 | done (known gaps) |
| [P1-11](P1-11-context-window.md) | Investigate the model's context window | P1-10 | doing |

## Phase 2: Guardrails and red team

| Ticket | Title | Depends on | Status |
|---|---|---|---|
| [P2-01](P2-01-guard-module.md) | guard module and stages | P1-09 | done |
| [P2-02](P2-02-injection-classifier.md) | Injection screen (G2, G4) | P2-01 | done |
| [P2-03](P2-03-secrets-and-pii.md) | Secret and personal-data checks (G4, G5, G6) | P2-01, P1-01 | done |
| [P2-04](P2-04-grounding-freshness.md) | Grounding, freshness and claim–action checks (G5) | P2-01, P1-09 | done |
| [P2-05](P2-05-rate-limits.md) | Rate limits and budgets (G1) | P2-01 | done |
| [P2-06](P2-06-guardrail-reporting.md) | Guardrail reporting and promptfoo assertions | P2-02, P2-03, P2-04 | done |
| [P2-07](P2-07-red-team.md) | Red-team suite | P2-06, P0-07 | done |

## Phase 3: Mattermost integration

| Ticket | Title | Depends on | Status |
|---|---|---|---|
| [P3-01](P3-01-mattermost-intake.md) | Mattermost connector: bots, WebSocket intake and trigger filter | P1-10 | done |
| [P3-02](P3-02-queue-and-verified-token.md) | Agent workers and the run token from the verified post | P3-01, P1-02 | done |
| [P3-03](P3-03-replies-and-smoke.md) | Thread replies through the outbox and smoke suite | P3-02 | done |
| [P3-04](P3-04-thread-context.md) | Thread context from Mattermost | P3-03 | done |

## Phase 3.1: Audit log and alerts

| Ticket | Title | Depends on | Status |
|---|---|---|---|
| [P3.1-01](P3.1-01-audit-log.md) | Audit log and refused-attempt alerts | P3-03 | done |
| [P3.1-02](P3.1-02-alerts-page.md) | Alerts page | P3.1-01 | done |

## Phase 3.2: Progress while a coworker works

| Ticket | Title | Depends on | Status |
|---|---|---|---|
| [P3.2-01](P3.2-01-progress-events.md) | Progress events from the worker | P3-03, P4-03 | done |
| [P3.2-02](P3.2-02-progress-in-mattermost.md) | Show progress in Mattermost | P3.2-01 | done |
| [P3.2-03](P3.2-03-progress-in-the-app.md) | Show progress in the mobile app | P3.2-02 | done |

## Phase 4: Config and setup

| Ticket | Title | Depends on | Status |
|---|---|---|---|
| [P4-01](P4-01-config-storage.md) | Versioned coworker config | P1-10 | done |
| [P4-02](P4-02-setup-flow.md) | /kraki setup flow | P4-01, P3-03 | done (known gaps) |
| [P4-03](P4-03-keycloak-clients.md) | Keycloak: worker pool client and coworker pause | P4-02 | done |

## Phase 5: Writes with approval

| Ticket | Title | Depends on | Status |
|---|---|---|---|
| [P5-01](P5-01-proposals-and-approvals.md) | Proposed writes and approvals | P3-03, P2-03 | done (known gaps) |
| [P5-02](P5-02-scheduler.md) | Read-only scheduler | P4-01 | dropped |
| [P5-03](P5-03-wiki-roles-and-page-proposals.md) | Wiki read with the requester's roles, and proposed wiki pages | P1-06, P5-01 | todo |

## Phase 6: Production path

| Ticket | Title | Depends on | Status |
|---|---|---|---|
| [P6-01](P6-01-production-path.md) | Production path (write-up) | - | todo |

## Phase 7: Metrics

Where each kind of metric lives: ADR 0019. Background: [docs/research/agent-metrics.md](../research/agent-metrics.md).

| Ticket | Title | Depends on | Status |
|---|---|---|---|
| [P7-01](P7-01-run-facts.md) | Facts about each run on the trace and in the run report | - | todo |
| [P7-02](P7-02-run-finished-event.md) | One `run_finished` record per production run | P7-01, P3.1-01 | todo |
| [P7-03](P7-03-eval-reliability-numbers.md) | Comparable reliability numbers and run health in the eval viewer | P7-01 | todo |
| [P7-04](P7-04-refusal-correctness.md) | Refusal correctness: answering when it should, refusing when it should | - | todo |
| [P7-05](P7-05-platform-numbers-page.md) | Platform numbers page in the auditor | P7-02, P3.1-02 | todo |
| [P7-06](P7-06-prometheus-in-production.md) | Live health metrics to Prometheus (production) | P6-01, P7-01 | later |


## Phase 8: Questions from the data

What Redmine, Gitea and the wiki can answer that Kraki couldn't. Background: [docs/research/kraki-questions.md](../research/kraki-questions.md).

| Ticket | Title | Depends on | Status |
|---|---|---|---|
| [P8-01](P8-01-ticket-queue-filters.md) | Ticket queue filters: unassigned, untouched, oldest first, by tracker | P1-05 | doing |
| [P8-02](P8-02-team-members.md) | Team members in `who_owns` | P1-04 | doing |
| [P8-03](P8-03-pr-review-state.md) | Review state in `list_prs` | P1-04 | doing |
| [P8-04](P8-04-list-docs.md) | `list_docs`: the wiki's pages with their last update | P1-06 | doing |
| [P8-05](P8-05-repo-history.md) | `repo_history`: recent changes in one repository | P1-04 | doing |
| [P8-06](P8-06-questions-from-the-data-cases.md) | Eval cases from the data: the Q set | P8-01 to P8-05 | doing |
