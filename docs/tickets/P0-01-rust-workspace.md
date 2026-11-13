# P0-01: Rust workspace from the agent skeleton

**Phase:** 0, Walking skeleton and eval harness · **Status:** done · **Depends on:** none
**References:** ADR 0007, ADR 0008

## Goal

A Cargo workspace in this repo with the agent skeleton moved in, renamed, and stripped of the shop-specific parts, so later tickets add Foo tools instead of fighting old ones.

## Tasks

- [x] Create a root `Cargo.toml` workspace with members `crates/agent` and `xtask` (gateway and MCP crates are added in phase 1).
- [x] Copy the skeleton agent into `crates/agent`, rename the package and service to `coworker-agent`, keep the model loop, the OpenAI-compatible API, the GenAI span helpers and telemetry setup.
- [x] Remove the shop tools, the seeded store and the refund-specific guard; keep the tool *outcome* type (Ok / Rejected / Invalid call) and the mock model for tests.
- [x] Replace compiled-in constants (agent id, name, prompt, step limit) with a `CoworkerConfig` struct loaded from one hard-coded value, shaped like ADR 0007.
- [x] Add a `Dockerfile` for the agent and keep `cargo test` green.

## Done when

- `cargo build` and `cargo test` pass at the workspace root.
- The agent starts, answers `POST /v1/chat/completions` with the mock model, and emits `invoke_agent` and `chat` spans.
- No reference to orders, refunds or the old shop remains.
