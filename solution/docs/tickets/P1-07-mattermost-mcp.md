# P1-07: Mattermost MCP server (read)

**Phase:** 1, Read-only coworker · **Status:** done · **Depends on:** [P1-03](P1-03-mcp-gateway.md)
**References:** ADR 0001, ADR 0006

## Goal

Read threads and channels the requester belongs to.

## Tasks

- [x] Bot token; membership check for the requester.
- [x] Thread and recent channel posts.
- [x] Off-limits channels refused.

## Done when

- Non-member and off-limits reads refused (cases P2, P3).

## As built

- Uses an admin token plus an explicit membership check. The tool is `read_channel`; threads come with the production intake (P3).
- Internal tools `whois` and `channel_info` accept only the gateway's own token.
