# P2-01: guard module and stages

**Phase:** 2, Guardrails and red team · **Status:** todo · **Depends on:** [P1-09](P1-09-reply-envelope.md)
**References:** ADR 0008

## Goal

One trait, named stages, verdicts the loop acts on.

## Tasks

- [ ] `Guard` trait, `Stage`, `Action` (allow, flag, redact, correct, block), `Verdict`.
- [ ] Rules selected from the config; fail closed for block rules, flag on error for flag rules.
- [ ] Correction-turn mechanism shared by G5 rules.

## Done when

- Unit tests per action; verdicts recorded in `x_agent.guardrails`.
