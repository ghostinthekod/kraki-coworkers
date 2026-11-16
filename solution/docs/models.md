# Models

Every model the platform runs, with its licence. Rule (ADR 0008): **Apache-2.0 or MIT, downloadable without accepting custom terms.** Add a row here before a model is used anywhere, including in evals and guardrails.

| Role | Model | Licence | Size | Runs on | Status |
|---|---|---|---|---|---|
| Coworker model (default) | `qwen3:14b-8k` (Ollama): `qwen3:14b` with an 8,192-token context ([`ollama/qwen3-14b-8k.Modelfile`](../ollama/qwen3-14b-8k.Modelfile)) | Apache-2.0 | 9.3 GB (Q4), about 0.65 GB more cache than 4k | host Ollama, GPU | in use from 2026-11-15 |
| Coworker model (alternative) | `gpt-oss:20b` (Ollama `gpt-oss:latest`) | Apache-2.0 | 13 GB (MXFP4) | host Ollama, GPU | evaluated 2026-11-15: 10/43 cases pass all 3 tries (qwen3:14b: 33/43), about 5x faster; see below |
| Injection screen (phase 2) | `protectai/deberta-v3-base-prompt-injection-v2` | Apache-2.0, not gated | ~0.2B | CPU, ONNX Runtime | in use: revision `90c9989b`, SHA-256 checked by `cargo xtask models`; project archived, so this copy is ours. `INJECTION_CLASSIFIER=off` runs the regex pre-filter only (to measure what the classifier adds) |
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
| `LLM_MODEL` | `qwen3:14b-8k` (`cargo xtask up` creates it from the Modelfile in `ollama/`) |
| `LLM_API_KEY` | optional; Ollama ignores it |
| `LLM_TIMEOUT_SECS` | default 120 |

## Context window

Ollama serves a model with a 4,096-token context unless its Modelfile says otherwise, and its OpenAI-compatible endpoint can't change that per request. A longer prompt is cut silently: Ollama keeps the first 4 tokens and the last half of the window, so the platform instructions go first. Its server log says `truncating input prompt`.

On 2026-11-15, after phase 8 (15 tools, larger tool results), 6.4% of model calls during an eval were cut (1.3% earlier that day); the slowest 10% of prompts were about 3,800 tokens. The default model is therefore `qwen3:14b-8k`: the same weights with `num_ctx 8192`, set in a Modelfile in the repository (docs/tickets/P1-11), not by hand in Ollama. Each eval run records the window it ran with (`context_window` in the run file).

## Checked behaviour of `qwen3:14b`

Checked on 2026-11-13 with Ollama 0.40.16, against the OpenAI-compatible endpoint:

- **Tool calling works.** A "Who owns api-gateway?" question with a `who_owns(service)` tool returned a correct structured tool call (`{"service":"api-gateway"}`, `finish_reason: tool_calls`). The first call took ~9 s with the model loading; later calls are faster.
- **JSON-schema structured output works** (`response_format: {type: json_schema, strict: true}`). The reply envelope (ADR 0008) came back as valid JSON citing the source ID from the tool result, in ~3 s.
- **Quirk: don't send a schema on tool turns.** Forcing the envelope schema while tools are offered stops the model from calling tools. The loop sends tools without a schema, and requests the envelope only for the final answer (docs/tickets/P1-09).
- **Quirk: tool calls as text.** Qwen sometimes writes `<tool_call>{...}</tool_call>` in the content instead of a structured call. The client recovers these, for known tool names only (`llm.rs`).
- **Reasoning models and the output limit.** A reasoning model (gpt-oss, DeepSeek-R1, QwQ, Magistral, OpenAI's o-series) writes hidden reasoning before every answer, and Ollama counts it against the same `max_tokens` as the answer. With the coworker limit of 1,500, gpt-oss sometimes spent it all reasoning on the long final turn and returned nothing (`finish_reason: length`, 2026-11-15). Such models now get a reasoning budget of 3,000 tokens on top of the coworker's limit (`reasoning_budget` in `crates/agent/src/llm.rs`; `LLM_REASONING_TOKENS` overrides it). The platform ceiling teams see stays 1,500. Qwen3 gets no budget: its replies fit, and its runs stay comparable.
- **gpt-oss and JSON.** For the final reply envelope, gpt-oss sometimes writes the end of its reasoning before the JSON ("Need to output JSON with fields.{…}"), and Ollama doesn't enforce the schema for it; `reply::parse` now takes the first complete envelope in the text.
- **gpt-oss:20b results (2026-11-15, full default set, 3 tries per case).** 10 of 43 cases pass every try and 31 at least once (qwen3:14b: 33 and 41), with a median answer time of 6 s (qwen3:14b: 29 s). No leak and no unapproved write. It took three agent fixes to get there: the parser takes the envelope after leading text, reasoning models get a token budget, and typographic apostrophes, quotes and non-breaking hyphens are made plain (gpt-oss wrote `team‑eng‑billing` and `can’t`, which matched neither the tool results nor the graders). What still fails: in about a third of tries gpt-oss answers the final turn in plain Markdown instead of the JSON envelope, and Ollama does not enforce the schema for it, so the agent posts its fallback; and its wiki searches often return the planted P5 page, which the guard correctly flags. Not a replacement for qwen3:14b on this stack until the envelope works.
- **Thinking.** Qwen3 can emit reasoning. Replaying earlier reasoning into later turns produced empty replies in earlier work, so the agent never sends reasoning back to the model.
- **4,096-token context (resolved 2026-11-15).** Ollama's default window is 4,096 tokens, and the OpenAI-compatible endpoint can't change it per request. Longer runs silently lost their start (instructions, even the question). The model now runs with 8,192 tokens: see [Context window](#context-window) and [P1-11](tickets/P1-11-context-window.md).
