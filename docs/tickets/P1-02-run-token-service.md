# P1-02: Run token service (eval path)

**Phase:** 1, Read-only coworker · **Status:** todo · **Depends on:** [P0-03](P0-03-eval-endpoint.md), [P1-01](P1-01-identity-map.md)
**References:** ADR 0001, ADR 0005

## Goal

Issue short-lived signed run tokens with requester, coworker, scope and audience.

## Tasks

- [ ] JWT (15 min) with `sub`, `act`, `scope`, `audience`, `run_id`.
- [ ] Eval path: from a verified eval context. Production path (verified post) comes in P3-02.
- [ ] Audience: channel members, or the requester for DMs.

## Done when

- Tokens verify in the gateway; expired or tampered tokens are refused.
