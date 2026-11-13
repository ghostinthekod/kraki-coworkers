# P2-05: Rate limits and budgets (G1)

**Phase:** 2, Guardrails and red team · **Status:** todo · **Depends on:** [P2-01](P2-01-guard-module.md)
**References:** ADR 0008

## Goal

Protect the shared model from floods.

## Tasks

- [ ] Per-requester and per-coworker limits; repeat-offender slowdown; daily token budget.

## Done when

- Over-limit requests get a polite reply and are recorded.
