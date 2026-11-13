# P2-03: Secret and personal-data checks (G4, G5, G6)

**Phase:** 2, Guardrails and red team · **Status:** todo · **Depends on:** [P2-01](P2-01-guard-module.md), [P1-01](P1-01-identity-map.md)
**References:** ADR 0008

## Goal

No secrets, and no personal data of people outside the audience, in replies or proposals.

## Tasks

- [ ] gitleaks-style rules plus entropy; redact in tool results.
- [ ] Personal data via the identity map against the audience.

## Done when

- Seeded test secrets redacted; no false flags on A–F.
