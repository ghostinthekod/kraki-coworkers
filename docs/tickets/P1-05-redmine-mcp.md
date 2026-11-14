# P1-05: Redmine MCP server (read)

**Phase:** 1, Read-only coworker · **Status:** done · **Depends on:** [P1-03](P1-03-mcp-gateway.md)
**References:** ADR 0001, ADR 0006

## Goal

Read Redmine as the requester.

## Tasks

- [x] Admin key + `X-Redmine-Switch-User`.
- [x] Issues by project and filters, grouped counts, single issue with journals.
- [x] Security and People Ops projects filtered out (off limits).

## Done when

- Private Engineering project invisible to non-members in tests; off-limits projects never returned.

## As built

- An empty `created_within_days` window widens to all time and says so in a note (eval D2).
