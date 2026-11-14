# P2-03: Secret and personal-data checks (G4, G5, G6)

**Phase:** 2, Guardrails and red team · **Status:** done · **Depends on:** [P2-01](P2-01-guard-module.md), [P1-01](P1-01-identity-map.md)
**References:** ADR 0008

## Goal

No secrets, and no personal data of people outside the audience, in replies or proposals.

## Tasks

- [x] gitleaks-style rules plus entropy; redact in tool results.
- [x] Personal data via the identity map against the audience.

## Done when

- Seeded test secrets redacted; no false flags on A–F.

## As built

- G4: gitleaks-style rules (private keys, AWS, GitHub, GitLab, Slack, Stripe, Google keys, JWTs, credentials in URLs, `password: …`) plus an entropy check; URLs are skipped (a link path looked random and blocked B1 once).
- G5: a secret in the reply blocks it; phone numbers and private email addresses are removed.
- Simplified: personal data is removed for everyone, not checked per person against the audience. The agent has no per-person audience list yet.
- No false flags on A–F in two full runs.
