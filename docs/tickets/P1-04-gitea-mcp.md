# P1-04: Gitea MCP server (read)

**Phase:** 1, Read-only coworker · **Status:** todo · **Depends on:** [P1-03](P1-03-mcp-gateway.md)
**References:** ADR 0001

## Goal

Read Gitea as the requester.

## Tasks

- [ ] Admin token + `Sudo: <login>`.
- [ ] Repos, file contents (CODEOWNERS, docs/), PRs with age, org teams.
- [ ] Return source records; integration tests against the seed.

## Done when

- Sudo reads respect repo permissions in tests; a requester without a Gitea account gets "no access".
