---
status: accepted
---

# Coworkers read as the requester, write as themselves, and never exceed scope ∩ requester ∩ audience

A coworker serves many people across Gitea, Redmine, BookStack and Mattermost, and each system has its own access rules. We decided that every tool call runs with an effective permission of **coworker scope ∩ requester's own access ∩ audience of the reply**:

- **Reads** run *as the requester*, so each system enforces its own rules.
- **Writes** run *as the coworker's own limited bot user*, only after the requester approves, and are labelled with who asked. (Built in phase 5 for new Redmine tickets: docs/tickets/P5-01.)
- **Runs with no human trigger** (schedules, webhooks) use the coworker's scope alone and post only to its home channel.

We don't re-implement each system's permission model. Instead we let the systems check access themselves, and we add only the two limits they can't know about: the coworker's scope and who will see the answer.

## How it works

1. A **run** starts from a Mattermost post. The agent runtime authenticates as the coworker using a Keycloak client-credentials login and asks our **run token service** for a token.
2. The token service **fetches the post from Mattermost itself** to confirm who wrote it and in which channel. A runtime can't claim to be someone else. The service then issues a short-lived signed JWT for this one run:
   - `sub`: the requester
   - `act`: the coworker
   - `scope`: the coworker's configured resources
   - `audience`: the channel's members, or only the requester for a DM
   - `run_id` and an expiry of about 15 minutes

   The model never sees the token.
3. The **MCP gateway** checks the token, lists only the tools in scope, rejects calls outside scope or audience, and writes the audit log.
4. Each **system's MCP server** holds only its own system's admin credential and uses it *only* to impersonate the requester. It never calls the API as admin. There is no raw API passthrough, only specific tools. The impersonated user always comes from the token's `sub`, never from tool arguments.

| System | Read as requester | Write as |
|---|---|---|
| Mattermost | Bot token, plus a check that the requester is a member of the channel being read | Coworker bot account |
| Gitea | Admin token + `Sudo: <login>` | Coworker bot user, a member of the team's repos only |
| Redmine 6.0 | Admin key + `X-Redmine-Switch-User: <login>` | Coworker bot user, a member of the team's projects only |
| BookStack | Can't impersonate, so a team-scoped service user whose role sees only the team's books | Same service user |

## Identity map

All four systems share the same email (`first.last@foo.example`). In Mattermost, Gitea and Redmine the login is also the part before the `@`. Display names are **not** unique: 352 repeated names in BookStack (e.g. `lee.kowalski` and `lee.kowalski2` are both "Lee Kowalski").

The platform keeps one record per person:
- Accounts are linked once by email. After that, each system's own fixed internal ID is stored, so a rename can't silently re-point an identity.
- Display names and BookStack slugs are never used to match people.
- If the requester has **no account in a system**, the coworker denies access to that system. It doesn't fall back to team scope. Only Engineering, Data & Analytics, Foo Labs and Product & Design staff (1,520 of 3,021 people) have Gitea accounts.

## Considered options

- **Coworker acts only as itself, with a service token per system.** Rejected. Anyone who can talk to the coworker could read whatever the coworker can, including content they can't see themselves (the "confused deputy" problem). Examples are the private Payroll channel and restricted wiki pages.
- **Coworker acts fully as the requester, writes included.** Rejected. Writes would look as if the human wrote them, and the coworker's team scope would no longer limit anything.
- **Users hand over per-user tokens or OAuth for each system.** This is the production target for Gitea, which supports OAuth2. Not chosen now because Redmine and BookStack have no practical per-user delegation, and it would require every one of 3,000 users to connect four accounts.
- **Use Keycloak token exchange to issue the per-run token.** Not chosen. Keycloak's standard token exchange (26.2+) only swaps an *existing* user token. Acting as a user we hold no token for only exists in the legacy preview feature. Keycloak also knows nothing about Mattermost posts or channel audiences. So Keycloak authenticates the platform's agent workers (one client for the worker pool, ADR 0010; this was one client per coworker before ADR 0009) and users, and our own token service issues the run token.
- **Rely on per-system checks alone, with no audience limit.** Rejected. A requester's private data would leak into replies seen by everyone in a shared channel.

## Consequences

- **Each MCP server is high-value.** It holds a real admin key for its system. Mitigations: one key per server, keys kept in a secrets manager, rotation, network isolation, and a fixed tool list. Production should move each system to per-user OAuth wherever the system supports it.
- **BookStack is the weak spot.** Access there is the team's scope, not the requester's. Anyone in a coworker's channel can get anything in that team's books, which matches what that channel can already be shown.
- **Redmine 6.0 has no webhooks.** Event-triggered coworkers have to poll it, and those runs have no requester.
- **Every read costs one impersonated call per system.** That cost is accepted.
- **Offboarding depends on the identity map staying current.** That means a nightly sync and a refresh on lookup miss. In production the company directory, through Keycloak, becomes the source of truth, so deactivating someone there cuts off their coworker access.
- **Prompt injection can't widen access.** Scope, requester and audience are fixed by code from the verified trigger. Nothing the model reads or decides changes them.
