# P0-02: Openly licensed local model on Ollama

**Phase:** 0, Walking skeleton and eval harness · **Status:** done · **Depends on:** [P0-01](P0-01-rust-workspace.md)
**References:** ADR 0008

## Goal

The agent talks to a local model that meets the licence rule (Apache-2.0 or MIT, not gated) and supports tool calling and JSON-schema structured output.

## Tasks

- [x] Choose the default model (proposal: Qwen3, Apache-2.0) and record its licence and size in `docs/models.md`.
- [x] Configure the agent via `LLM_BASE_URL`, `LLM_MODEL`, `LLM_API_KEY` against Ollama's OpenAI-compatible endpoint (host Ollama, reached from Compose via `host.docker.internal`).
- [x] Check that tool calls and `response_format` JSON schema work with the chosen model; note any quirks (e.g. reasoning output) in `docs/models.md`.

## Done when

- A request through the agent reaches the model and returns a reply.
- `docs/models.md` lists every model the platform uses with its licence.
