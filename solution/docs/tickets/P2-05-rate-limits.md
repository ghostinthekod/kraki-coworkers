# P2-05: Rate limits and budgets (G1)

**Phase:** 2, Guardrails and red team · **Status:** done · **Depends on:** [P2-01](P2-01-guard-module.md)
**References:** ADR 0008

## Goal

Protect the shared model from floods.

## Tasks

- [x] Per-requester and per-coworker limits; repeat-offender slowdown; daily token budget.

## Done when

- Over-limit requests get a polite reply and are recorded.

## As built

- `crates/agent/src/limits.rs` (now `domain/limits.rs`, checked by the API and, since 2026-11-15, the worker too), in memory: 20 requests per person and 120 per coworker per minute, a 5-minute cooldown after 3 refusals in 10 minutes, a daily token budget per coworker (2,000,000), and a 4,000-character message limit. All set by env.
- Refusals are polite replies with a G1 verdict. With several agent workers (ADR 0009) this moves to a shared store.
