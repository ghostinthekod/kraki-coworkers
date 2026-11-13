# P1-03: MCP gateway

**Phase:** 1, Read-only coworker · **Status:** todo · **Depends on:** [P1-02](P1-02-run-token-service.md)
**References:** ADR 0001, ADR 0006

## Goal

One place that checks every tool call against the run token and the off-limits list, and audits it.

## Tasks

- [ ] Token check; tool list filtered by coworker scope.
- [ ] Off-limits list by system ID (ADR 0006), refusals as Rejected outcomes.
- [ ] Audit log of every call (requester, coworker, tool, resource, outcome).
- [ ] Spans per call, joined to the run trace.

## Done when

- Calls naming off-limits resources are refused and audited; out-of-scope calls are refused.
