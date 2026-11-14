# P1-08: Task-shaped tools and source records

**Phase:** 1, Read-only coworker · **Status:** done · **Depends on:** [P1-04](P1-04-gitea-mcp.md), [P1-05](P1-05-redmine-mcp.md), [P1-06](P1-06-bookstack-mcp.md), [P1-07](P1-07-mattermost-mcp.md)
**References:** use-cases.md, ADR 0008

## Goal

The tools the use cases need, each returning source records.

## Tasks

- [x] `search_docs`, `read_doc`, `who_owns`, `list_prs`, `query_tickets`, `read_thread`.
- [x] Source record `{id, system, url, updated_at, restriction, stale}`; `stale` computed from the config threshold.
- [x] Sources collected into `x_agent.sources`.

## Done when

- Each tool has unit tests; `who_owns(api-gateway)` returns team-eng-api-gateway from CODEOWNERS.

## As built

- `read_thread` became `read_channel`; `read_ticket`, `list_repo_files`, `read_repo_file` and `find_runbook` were added.
