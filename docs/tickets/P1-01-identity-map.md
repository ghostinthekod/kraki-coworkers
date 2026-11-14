# P1-01: Identity map

**Phase:** 1, Read-only coworker · **Status:** done · **Depends on:** [P0-01](P0-01-rust-workspace.md)
**References:** ADR 0001

## Goal

Map a person across Mattermost, Gitea, Redmine and BookStack by email, stored by each system's own ID.

## Tasks

- [x] Sync job reading users from all four systems; link by email; store system IDs.
- [x] Lookup by Mattermost user ID; "no account" is an explicit result.
- [ ] Refresh on lookup miss; nightly full sync.

## Done when

- All 3,021 people linked; 1,520 have Gitea; no match uses display names (352 duplicates in BookStack).

## As built

- Built as a **distributed** identity map instead of a synced table. The gateway gets the requester's email from Mattermost (internal `whois` tool). Each MCP server maps that email to its own account when it is called: Gitea and Redmine by login (the part before @), BookStack by email.
- No sync job and no nightly refresh: every lookup is live, so leavers and renames show up at once. "No account" is an explicit rejected outcome (eval B4).
- Display names are never used.
