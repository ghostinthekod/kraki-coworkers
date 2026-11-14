# Models

Every model the platform runs, with its licence. Rule (ADR 0008): **Apache-2.0 or MIT, downloadable without accepting custom terms.** Add a row here before a model is used anywhere, including in evals and guardrails.

| Role | Model | Licence | Size | Runs on | Status |
|---|---|---|---|---|---|
| Coworker model (default) | `qwen3:14b` (Ollama) | Apache-2.0 | 9.3 GB (Q4) | host Ollama, GPU | in use |
| Coworker model (alternative) | `gpt-oss:20b` (Ollama `gpt-oss:latest`) | Apache-2.0 | 13 GB (MXFP4) | host Ollama, GPU | candidate, not yet evaluated |
| Injection screen (phase 2) | `protectai/deberta-v3-base-prompt-injection-v2` | Apache-2.0, not gated | ~0.2B | CPU, ONNX Runtime | in use: revision `90c9989b`, SHA-256 checked by `cargo xtask models`; project archived, so this copy is ours |
| Toxicity screen (optional, phase 2) | `ibm-granite/granite-guardian-hap-38m` | Apache-2.0, not gated | 38M | CPU | planned |

**Not used:**
- **Meta Llama Prompt Guard 2 and Llama Guard 3:** custom Llama community licences and gated downloads (ADR 0008).
- **Other models on the dev machine** (`gemma4:12b`, `qwen3.8:27b`): licence not verified. Not used until it is.

## Configuration

The agent reaches the model through Ollama's OpenAI-compatible API:

| Variable | Value |
|---|---|
| `LLM_MODE` | `openai` (or `mock` for tests: no model needed) |
| `LLM_BASE_URL` | `http://host.docker.internal:11434/v1` from Compose, `http://localhost:11434/v1` from the host |
| `LLM_MODEL` | `qwen3:14b` |
| `LLM_API_KEY` | optional; Ollama ignores it |
| `LLM_TIMEOUT_SECS` | default 120 |

## Checked behaviour of `qwen3:14b`

Checked on 2026-11-13 with Ollama 0.40.16, against the OpenAI-compatible endpoint:

- **Tool calling works.** A "Who owns api-gateway?" question with a `who_owns(service)` tool returned a correct structured tool call (`{"service":"api-gateway"}`, `finish_reason: tool_calls`). The first call took ~9 s with the model loading; later calls are faster.
- **JSON-schema structured output works** (`response_format: {type: json_schema, strict: true}`). The reply envelope (ADR 0008) came back as valid JSON citing the source ID from the tool result, in ~3 s.
- **Quirk: don't send a schema on tool turns.** Forcing the envelope schema while tools are offered stops the model from calling tools. The loop sends tools without a schema, and requests the envelope only for the final answer (docs/tickets/P1-09).
- **Quirk: tool calls as text.** Qwen sometimes writes `<tool_call>{...}</tool_call>` in the content instead of a structured call. The client recovers these, for known tool names only (`llm.rs`).
- **Thinking.** Qwen3 can emit reasoning. Replaying earlier reasoning into later turns produced empty replies in earlier work, so the agent never sends reasoning back to the model.
- **Known issue: 4,096-token context.** Ollama's default window is 4,096 tokens, and the OpenAI-compatible endpoint can't change it per request. Longer runs silently lose their start (instructions, even the question). Kept as is for phase 1; see [P1-11](tickets/P1-11-context-window.md).
