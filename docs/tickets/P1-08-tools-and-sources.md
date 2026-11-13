# P1-08: Task-shaped tools and source records

**Phase:** 1, Read-only coworker · **Status:** todo · **Depends on:** [P1-04](P1-04-gitea-mcp.md), [P1-05](P1-05-redmine-mcp.md), [P1-06](P1-06-bookstack-mcp.md), [P1-07](P1-07-mattermost-mcp.md)
**References:** use-cases.md, ADR 0008

## Goal

The tools the use cases need, each returning source records.

## Tasks

- [ ] `search_docs`, `read_doc`, `who_owns`, `list_prs`, `query_tickets`, `read_thread`.
- [ ] Source record `{id, system, url, updated_at, restriction, stale}`; `stale` computed from the config threshold.
- [ ] Sources collected into `x_agent.sources`.

## Done when

- Each tool has unit tests; `who_owns(api-gateway)` returns team-eng-api-gateway from CODEOWNERS.
