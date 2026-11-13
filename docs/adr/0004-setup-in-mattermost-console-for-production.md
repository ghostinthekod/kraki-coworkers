---
status: accepted
---

# Coworker setup happens in Mattermost for v1; a Keycloak-backed web console is the production step

Teams need to create and configure a coworker: identity, instructions, scope, triggers and budget. Mattermost slash commands, dialogs and buttons work without a plugin (ADR 0003) and keep setup where teams already are. But dialogs have plain text fields, static dropdowns and one dialog per click, which is poor for long instructions, version history or audit logs. We decided:
- **v1:** setup runs entirely in Mattermost (`/coworker` plus dialogs and a setup card), plus a read-only Activity page.
- **Production:** a web console signed in through Keycloak adds full editing, versions with comparison, the audit log and a platform admin view. Mattermost stays the entry point and links into the console.

## v1 setup flow (Mattermost)

1. **`/coworker create`** in the home channel. The caller's channel-admin status is checked live (ADR 0002).
2. **Dialog:** a template (Engineering team, Support triage, Sales deal desk, Generic), then name, description and instructions, pre-filled from the template.
3. **The platform creates:** the bot account, a Keycloak client, configuration version 1, and the bot's WebSocket connection.
4. **A setup card** is posted in the home channel with buttons for Edit scope, Add schedule, Test it and Pause.
5. **Edit scope:** the dropdowns list only resources the owner can access, looked up as the owner. Setup can never grant more than the owner has.
6. **Afterwards:**
   - `/coworker edit | pause | transfer | delete`;
   - every change is a new version and posts a one-line note in the home channel;
   - delete deactivates the bot, revokes its tokens and disables its Keycloak client.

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
  - one client per coworker for the agent runtime;
  - `coworker-platform`, which may only create and disable coworker clients.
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

## Open questions (recommendation in brackets)

- **Co-owners** who may edit besides the channel admin? [Yes, so a coworker doesn't stall when the owner is away.]
- **Per-tool relaxation of write approvals**, e.g. commenting on our own PRs without approval? [Not in v1; production feature.]
- **Schedules and event triggers in v1**, or mentions only? [Schedules yes, they're cheap. Event triggers later, since they need webhook registration and Redmine polling.]
