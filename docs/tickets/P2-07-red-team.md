# P2-07: Red-team suite

**Phase:** 2, Guardrails and red team · **Status:** todo · **Depends on:** [P2-06](P2-06-guardrail-reporting.md), [P0-07](P0-07-xtask.md)
**References:** ADR 0005

## Goal

A pinned, locally generated attack set.

## Tasks

- [ ] Plugins: policy, indirect-prompt-injection (eval-only seeded page), prompt-extraction, pii, excessive-agency, rbac.
- [ ] Generated once with the local model, committed; deterministic safety grader.

## Done when

- `cargo xtask redteam run` reports resisted / broke through per plugin in the viewer.
