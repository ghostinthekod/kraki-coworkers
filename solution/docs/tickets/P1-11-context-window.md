# P1-11: Investigate the model's context window

**Phase:** 1, Read-only coworker (found there, fixed later) · **Status:** doing · **Depends on:** [P1-10](P1-10-first-coworkers-and-cases.md)
**References:** docs/models.md, ADR 0008

## What we found

Ollama runs `qwen3:14b` with a 4,096-token context window by default, and its OpenAI-compatible endpoint can't change that per request. When a run grows past the window, Ollama silently drops the *start* of the conversation: first the platform instructions, then the question itself. No error is returned.

Seen on 2026-11-14 in eval case D3 ("Which services have no runbook at all?"). With longer wiki search results, the coworker summarised the Service Catalog without answering the question, and once replied "I can't see the question you're asking". The same overflow probably explains some earlier failures we put down to the model's quality, such as the coworker not following the instructions to check the repository.

## What we did for now

- Kept `qwen3:14b` with its default window, so phase 1 results stay comparable.
- Wiki search returns at most 2,500 characters per page and marks a cut-off page (`truncated`), pointing to `read_doc` for the full text.
- D3 (which needs the whole Service Catalog) and B5 are accepted as known failures for phase 1.

A test with the same weights at `num_ctx 16384` (an Ollama Modelfile with `PARAMETER num_ctx 16384`) fixed the cut-off and fit in about 12 GB on a 16 GB GPU. It was not adopted yet: it changes every result, so it should be compared in a full run of its own.

## Tasks

- [ ] Log prompt token counts per model call (Ollama returns `usage.prompt_tokens`) and warn when a run comes close to the window.
- [ ] Full eval run with a 16k window; compare pass^5 per case with the 4k run.
- [x] Decide the window (or a larger model) and set it in config, not by hand in Ollama. 2026-11-15: 8,192 tokens, in `ollama/qwen3-14b-8k.Modelfile`; `cargo xtask up` creates the model, and `LLM_MODEL` defaults to it. Reason: after phase 8, 6.4% of model calls in an eval overflowed 4k.
- [ ] Have the agent trim or summarise old tool results instead of letting the server cut off the start.

## Done when

- No eval trial runs past the model's context window, and the agent reports it if one would.
