---
status: accepted
---

# The agent crate in clean-architecture layers

The agent crate grew phase by phase into twelve modules side by side in `crates/agent/src/`. Two code reviews on 2026-11-15 (`docs/research/agent-code-review.md` and a two-axis review against the tickets and ADRs) found the usual cost of that: one 791-line module that knew everything, the model backend and the telemetry module depending on each other, environment variables read in seven files, the classifier as a hidden global, error kinds told apart by matching words in messages, and a worker with no tests because its decisions were tangled with NATS calls.

We decided: **the crate is split into layers whose dependencies point inward only**, and a test enforces it.

```text
  entry  ──►  application  ──►  ports  ──►  domain
    │              │              ▲
    └──► adapters ─┼──────────────┘   (adapters implement the ports)
                   ▼
             observability   (shared: spans and telemetry, used by every layer but domain)
```

| Layer | Holds | May not use |
|---|---|---|
| `domain/` | messages, the reply envelope, verdicts (rules and detectors as enums), text detectors, G1 limits, the run report | any other layer; tokio, reqwest, axum, OpenTelemetry, tracing, NATS, ONNX |
| `ports/` | the traits the application needs: `ChatModel` (typed `ModelError`), `Tool` / `Registry`, `InjectionScorer`, the progress sink | application, adapters, entry, settings |
| `application/` | the use case, *answer a question as a coworker*: the run, G2/G4/G5, the classifier call, `RunError` with the verdicts recorded before a failure | adapters, entry, settings; HTTP, NATS, ONNX |
| `adapters/` | the model backends, the gateway, the token service (typed reply), Keycloak, the ONNX classifier, audit events, NATS progress | application, entry |
| `entry/` | the HTTP API (evals) and the queue worker (Mattermost); the worker's retry and failure rules as pure functions | (anything inward) |
| `observability/` | every span attribute key, the span constructors, the OTLP setup | application, adapters, entry, ports, settings |
| `settings.rs` | every environment variable, read once into typed values | |

`main.rs` is the composition root: it reads the settings, builds the adapters and starts one entrance. `lib.rs` exposes the layers, so tests and tools can use them.

## Rules that come with it

- **Only `settings.rs` reads environment variables.** A number that doesn't parse is an error at start, not a silent default. `LLM_MODE` has no default: a deployment that forgot it used to answer with mock text.
- **Errors are typed where a caller must decide.** `ModelError` (unreachable, timeout, status, bad response) and `RunError` tell an outage from a broken job; `anyhow` stays everywhere else, as its own documentation recommends for applications.
- **Wire formats don't change.** Roles, rules, detectors and actions are enums serialized as the same strings as before, so the eval graders, the audit log and the alerts read them unchanged.
- **`tests/layering.rs`** reads the source and fails on any import that points outward, and on any environment read outside `settings.rs`.

## Considered options

- **Keep the flat layout and only fix the findings.** At about 3,400 lines a flat crate is fine by the Rust Book's standards, and the first review said so. Rejected because the findings themselves came from missing boundaries: the worker's retry rules couldn't be tested without NATS, the classifier couldn't be replaced in a test, and a new guardrail meant editing the 244-line loop.
- **Split into several crates** (domain, application, adapters). The compiler would enforce the boundaries. Rejected for now: three more crates to version and build for one binary; the layering test gives the same guarantee for the imports we care about.
- **`async_trait` for the ports.** Not needed: `ChatModel` uses `impl Future` in the trait (generic use), and `Tool` keeps hand-boxed futures because the registry needs `dyn Tool`.

## Consequences

- **Each module changes for one reason** and the longest file is the run's orchestration (about 400 lines, a third of it tests). The tests grew from 41 to 74 (P3.2: the worker's decisions, the token reply, outage classification, settings, URL filtering, verdicts kept on failure).
- **Observability is a shared module, not an adapter.** Tracing is cross-cutting; the application creates its spans through it. It knows nothing about the application.
- **G1 limits now apply on the Mattermost path too**, still counted per process (ADR 0008's shared store is a later step).
