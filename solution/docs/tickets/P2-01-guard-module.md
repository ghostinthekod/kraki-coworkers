# P2-01: guard module and stages

**Phase:** 2, Guardrails and red team · **Status:** done · **Depends on:** [P1-09](P1-09-reply-envelope.md)
**References:** ADR 0008

## Goal

One trait, named stages, verdicts the loop acts on.

## Tasks

- [x] `Guard` trait, `Stage`, `Action` (allow, flag, redact, correct, block), `Verdict`.
- [x] Rules selected from the config; fail closed for block rules, flag on error for flag rules.
- [x] Correction-turn mechanism shared by G5 rules.

## Done when

- Unit tests per action; verdicts recorded in `x_agent.guardrails`.

## As built

- `crates/agent/src/guard.rs` (now `domain/verdict.rs` and `domain/rules.rs`; rules became an enum on 2026-11-15): `Stage` (G1, G2, G4, G5), `Action` (allow, flag, redact, correct, block), `Verdict {stage, rule, detector, action, score, latency_ms, …}`. Functions per check rather than a `Guard` trait: every rule is code, so a trait added nothing yet.
- Rules are fixed in code for all coworkers in v1; per-config selection comes with stored configs (P4-01).
- Correction turn: grounding and claim-vs-action problems get one correction turn ("fix only these points, keep everything else"); `correct` if fixed, `flag` if not.
- Only safety verdicts set promptfoo's `guardrails.flagged`; quality corrections are recorded but don't count as false positives.
