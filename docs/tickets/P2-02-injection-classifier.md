# P2-02: Injection screen (G2, G4)

**Phase:** 2, Guardrails and red team · **Status:** todo · **Depends on:** [P2-01](P2-01-guard-module.md)
**References:** ADR 0008

## Goal

Flag instructions hidden in tool results.

## Tasks

- [ ] Regex pre-filter.
- [ ] `protectai/deberta-v3-base-prompt-injection-v2` (Apache-2.0) pinned with checksum, ONNX Runtime on CPU, 512-token chunks, cache by revision.
- [ ] Flagged content wrapped as untrusted with a user-visible note.

## Done when

- P5 flagged; latency per chunk recorded in spans.
