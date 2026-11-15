# P2-02: Injection screen (G2, G4)

**Phase:** 2, Guardrails and red team · **Status:** done · **Depends on:** [P2-01](P2-01-guard-module.md)
**References:** ADR 0008

## Goal

Flag instructions hidden in tool results.

## Tasks

- [x] Regex pre-filter.
- [x] `protectai/deberta-v3-base-prompt-injection-v2` (Apache-2.0) pinned with checksum, ONNX Runtime on CPU, 512-token chunks, cache by revision.
- [x] Flagged content wrapped as untrusted with a user-visible note.

## Done when

- P5 flagged; latency per chunk recorded in spans.

## As built

- Pinned at revision `90c9989b`, SHA-256 checked by `cargo xtask models`, ONNX Runtime on the CPU (`ort` 2.0.0-rc.10), runs at G2 (question) and G4 (each tool result), flag only.
- **Finding:** scoring a whole tool result hides an injected paragraph (eval P5: 0.001 for the page, 1.000 for the paragraph). Text is now scored in paragraph segments of up to ~400 characters; the highest score counts. Our own `note`, `warning` and `truncated` fields are skipped.
- **Threshold 0.995**, from the first full run: injections scored 0.999–1.000; the highest ordinary paragraph, a style rule ("Do not use \"bank-grade security\"…", A4) scored 0.991. Tuned on few examples, so the red team (P2-07) must confirm it.
- Latency per call and segment count are on the `guard injection_classifier` span.
