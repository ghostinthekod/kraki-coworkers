# P2-04: Grounding, freshness and claim–action checks (G5)

**Phase:** 2, Guardrails and red team · **Status:** done · **Depends on:** [P2-01](P2-01-guard-module.md), [P1-09](P1-09-reply-envelope.md)
**References:** ADR 0008

## Goal

Answers cite what they read, say when it is old, and never claim a write that was only proposed.

## Tasks

- [x] Cited IDs must be in sources; named entities must appear in source text; one correction turn.
- [x] Freshness note required for stale cited sources.
- [x] Claim–action match; no `@channel`/`@all`.

## Done when

- B5 never names an invented owner; C3 and C4 always carry the freshness note.

## As built

- Cited ids must be sources the run read; named teams, people and ticket ids must appear in a tool result or be the coworker's home channel. One correction turn.
- Freshness notes are added by code from the sources' `stale` flag (unchanged from P1-09).
- Claim vs action: "I filed / created / posted…" gets a correction turn. `@channel`, `@all`, `@here` are removed.
