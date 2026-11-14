---
status: accepted
---

# Coworker setup happens in Mattermost for v1; a Keycloak-backed web console is the production step

Teams need to create and configure a coworker: identity, instructions, scope, triggers and budget. Mattermost slash commands, dialogs and buttons work without a plugin (ADR 0003) and keep setup where teams already are. But dialogs have plain text fields, static dropdowns and one dialog per click, which is poor for long instructions, version history or audit logs. We decided:
- **v1:** setup runs entirely in Mattermost (`/coworker` plus dialogs and a setup card), plus a read-only Activity page.
- **Production:** a web console signed in through Keycloak adds full editing, versions with comparison, the audit log and a platform admin view. Mattermost stays the entry point and links into the console.

> **Update (phase 4, 2026-11-14):** built as described, with the command named **`/kraki`** instead of `/coworker`. Configs are stored as in ADR 0015. Mattermost dialogs limit a textarea to 3,000 characters; longer team instructions (up to 4,000) wait for the console. See docs/tickets/P4-02.

## v1 setup flow (Mattermost)

1. **`/coworker create`** in the home channel. The caller's channel-admin status is checked live (ADR 0002).
2. **Dialog:** a template (Engineering team, Support triage, Sales deal desk, Generic), then name, description and instructions, pre-filled from the template.
3. **The platform creates:** the bot account, configuration version 1, and the bot's WebSocket connection. (No Keycloak client: workers share one, ADR 0010.)
4. **A setup card** is posted in the home channel with buttons for Edit scope, Add schedule, Test it and Pause.
5. **Edit scope:** the dropdowns list only resources the owner can access, looked up as the owner. Setup can never grant more than the owner has.
6. **Afterwards:**
   - `/coworker edit | pause | transfer | delete`;
   - every change is a new version and posts a one-line note in the home channel;
   - pause sets `paused` in a new config version, so the run token service refuses it (ADR 0010);
   - delete deactivates the bot, revokes its tokens and marks the config deleted.

**Fixed by the platform:**
- The platform's own instructions come before team instructions, and teams can't remove them.
- Every write needs the requester's approval.
- Scope is checked again when the owner changes and once a night.

## Production console (Keycloak)

- **Sign-in:**
  - a backend-for-frontend web app using the OIDC authorization code flow with PKCE, with tokens kept server-side;
  - Keycloak realm `foo`, client `coworker-console`;
  - users connected to the company directory (this build: imported from Mattermost by username and email).
- **Authorisation:**
  - Keycloak holds only the `platform-admin` role;
  - channel-admin status is checked live in Mattermost and never copied into Keycloak, where it would go stale;
  - co-owners live in our database;
  - the person who signed in is mapped to their Mattermost user through the identity map (ADR 0001).
- **Keycloak clients:**
  - `coworker-console` for people;
  - `coworker-worker`, the login all agent workers share (ADR 0010; this replaces one client per coworker and the `coworker-platform` client that managed them).
- **Pages:**
  - your coworkers and the channels you admin;
  - for each coworker: Overview, Instructions (with a test chat panel), Scope, Triggers, Activity, Versions (comparison and rollback);
  - Platform admin: all coworkers, budgets, templates, pending grants, and a switch to stop every coworker at once.
- **BookStack scope changes** become requests in the platform admin queue. Granting a book to a team's service user is a BookStack admin action, because BookStack can't impersonate (ADR 0001).

## Considered options

- **Console only, from day one.** Rejected for v1: it's a web app, sign-in, sessions and user import on top of the agent platform, too much for the first version. Teams would also have to leave Mattermost to start.
- **Mattermost only, forever.** Rejected: dialogs can't handle long instructions, comparing versions or audit logs well, and there's nowhere for the platform admin view.
- **Configuration as code (YAML in a Gitea repo, reviewed through pull requests).** Rejected for team coworkers: Sales, Support, Finance, People, Legal, IT and Executive staff have no Gitea accounts. Used only for the platform's templates, which the platform team owns.
- **Mirroring channel-admin status into Keycloak groups.** Rejected: it would go stale, so it's checked live instead.

## Further decisions

**Co-owners.**
- The owner can name **up to 3 co-owners** from the home channel's members. Each team channel has exactly one admin, so without co-owners a coworker stalls when that person is away.
- Co-owners can edit everything **except deleting the coworker or transferring ownership**.
- The no-privilege-gain rule applies to whoever makes each change: a co-owner can only add resources they can access themselves.
- Rejected:
  - *owner only*: the coworker stalls whenever the owner is away, and system admins become the fallback for routine edits;
  - *any channel member*: no clear accountability.

**Write approvals.**
- **Fixed in v1:** every write needs the requester's approval.
- **Production:** owners may relax approval for a **platform-defined list of low-risk writes**, such as comments on in-scope issues and PRs. Creating, closing, merging, editing wiki pages and anything posted outside the home channel always need approval.
- Rejected:
  - *always fixed*: approving routine comments over and over trains people to click Approve without reading;
  - *owner decides per tool from day one*: too easy to remove the main safeguard against prompt injection.

> **Note (2026-11-14):** schedules are not built yet; phase 5 builds writes with approval only. The design below stands.

**Triggers in v1.**
- **Mentions, DMs, thread replies and schedules.**
- A **schedule** is a cron-style time plus a prompt set on the coworker. When it fires, it puts a job in the same queue a mention does. It has no requester, so it:
  - runs with the coworker's scope only;
  - posts only to the home channel;
  - is **read-only**, because nobody is there to approve a write;
  - is limited to hourly at most, counts against the team's budget, and pauses itself after repeated failures.
- **Event triggers come later:** Gitea and BookStack webhooks and Redmine polling. They need webhook registration per repo, polling and filtering so a busy repo doesn't start hundreds of runs. Event-triggered runs will follow the same no-requester rules.
- Rejected:
  - *mentions only*: schedules are cheap and cover the most-requested proactive work (digests, stale-PR lists);
  - *everything in v1*: event plumbing is the most expensive part and not needed to prove the platform.
