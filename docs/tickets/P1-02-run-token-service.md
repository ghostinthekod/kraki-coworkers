# P1-02: Run token service (eval path)

**Phase:** 1, Read-only coworker · **Status:** done · **Depends on:** [P0-03](P0-03-eval-endpoint.md), [P1-01](P1-01-identity-map.md)
**References:** ADR 0001, ADR 0005

## Goal

Issue short-lived signed run tokens with requester, coworker, scope and audience.

## Tasks

- [x] JWT (15 min) with `sub`, `act`, `scope`, `audience`, `run_id`.
- [x] Eval path: from a verified eval context. Production path (verified post) comes in P3-02.
- [x] Audience: channel members, or the requester for DMs.

## Done when

- Tokens verify in the gateway; expired or tampered tokens are refused.

## As built

- Lives in the gateway as `POST /tokens` (`crates/gateway/src/tokens.rs`). HS256 with `RUN_TOKEN_KEY`, 15 minutes. Claims: `sub`, `email`, `act`, `config_version`, `scope`, `audience`, `home_channel`, `freshness_threshold_days`, `run_id`.
- Eval path only: the signed eval context is checked again here, not trusted from the agent. The production path from a verified post is P3-02; asymmetric keys are a production change.
