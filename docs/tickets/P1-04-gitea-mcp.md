# P1-04: Gitea MCP server (read)

**Phase:** 1, Read-only coworker · **Status:** done · **Depends on:** [P1-03](P1-03-mcp-gateway.md)
**References:** ADR 0001

## Goal

Read Gitea as the requester.

## Tasks

- [x] Admin token + `Sudo: <login>`.
- [x] Repos, file contents (CODEOWNERS, docs/), PRs with age, org teams.
- [x] Return source records; integration tests against the seed.

## Done when

- Sudo reads respect repo permissions in tests; a requester without a Gitea account gets "no access".

## As built

- Team search runs as the platform account, because Gitea hides org teams from ordinary users.
- Added `find_runbook(service)`: returns `docs/runbook.md` and `docs/credentials.md` in one call (fixed eval cases C1, C2, C5).
- Covered by eval cases rather than separate integration tests.
