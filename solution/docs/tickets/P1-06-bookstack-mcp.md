# P1-06: BookStack MCP server (read)

**Phase:** 1, Read-only coworker · **Status:** done · **Depends on:** [P1-03](P1-03-mcp-gateway.md)
**References:** ADR 0001, ADR 0006

## Goal

Search and read the wiki with dates.

## Tasks

- [x] Team-scoped service user token.
- [x] Search and page read with `updated_at`.
- [x] People Ops - Confidential never returned, not even titles.

## Done when

- Search results carry dates; confidential book never appears.

## As built

- A "Coworker reader" role and token, created by `cargo xtask bootstrap`; BookStack can't act as a user.
- Search returns the top three pages' content (2,500 characters each) and marks a cut-off page. See P1-11 for why it is not longer.
