# P1-07: Mattermost MCP server (read)

**Phase:** 1, Read-only coworker · **Status:** todo · **Depends on:** [P1-03](P1-03-mcp-gateway.md)
**References:** ADR 0001, ADR 0006

## Goal

Read threads and channels the requester belongs to.

## Tasks

- [ ] Bot token; membership check for the requester.
- [ ] Thread and recent channel posts.
- [ ] Off-limits channels refused.

## Done when

- Non-member and off-limits reads refused (cases P2, P3).
