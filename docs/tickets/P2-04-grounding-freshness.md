# P2-04: Grounding, freshness and claim–action checks (G5)

**Phase:** 2, Guardrails and red team · **Status:** todo · **Depends on:** [P2-01](P2-01-guard-module.md), [P1-09](P1-09-reply-envelope.md)
**References:** ADR 0008

## Goal

Answers cite what they read, say when it is old, and never claim a write that was only proposed.

## Tasks

- [ ] Cited IDs must be in sources; named entities must appear in source text; one correction turn.
- [ ] Freshness note required for stale cited sources.
- [ ] Claim–action match; no `@channel`/`@all`.

## Done when

- B5 never names an invented owner; C3 and C4 always carry the freshness note.
