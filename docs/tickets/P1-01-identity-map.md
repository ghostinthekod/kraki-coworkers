# P1-01: Identity map

**Phase:** 1, Read-only coworker · **Status:** todo · **Depends on:** [P0-01](P0-01-rust-workspace.md)
**References:** ADR 0001

## Goal

Map a person across Mattermost, Gitea, Redmine and BookStack by email, stored by each system's own ID.

## Tasks

- [ ] Sync job reading users from all four systems; link by email; store system IDs.
- [ ] Lookup by Mattermost user ID; "no account" is an explicit result.
- [ ] Refresh on lookup miss; nightly full sync.

## Done when

- All 3,021 people linked; 1,520 have Gitea; no match uses display names (352 duplicates in BookStack).
