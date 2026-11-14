---
status: accepted
---

# Coworkers are anchored to a home channel and created by its channel admin

Foo's real teams are Mattermost channels, not Mattermost teams. The seed has 2 Mattermost teams (Foo Corp and Foo Labs, effectively workspaces) and about 300 `team-<dept>-<name>` channels:
- each team channel has about 11 members (median 11, 90th percentile 12);
- each has **exactly one channel admin**, in 318 channels;
- there are no Mattermost user groups (0, and custom groups need a paid licence);
- the only system admin and team admin is `admin`.

We decided:
- every **coworker** has one **home channel**, and that channel's members are its team;
- the home channel's **channel admin** (or a system admin) creates the coworker and becomes its **owner**;
- teams **opt in**: no channel gets a coworker automatically.

> **Note (phase 4):** in the seed, the one channel admin of every team channel is `admin`. Until team leads are made channel admins, only `admin` (or another system admin) can create coworkers.

## Rules

- **Creating.** Only the home channel's admin or a system admin can create a coworker. The platform creates the Mattermost bot account, because only system admins and plugins can, so teams never need admin rights.
- **No privilege gain by setup.** A coworker's scope can include only resources the owner can access themselves at setup time. It's checked again when the owner changes.
- **Using.** Anyone in a channel where the coworker is present can use it, under the effective-access rule from ADR 0001.
- **Joining other channels.** A coworker can be added to channels other than its home channel only with that channel's admin's approval. The audience rule then limits what it may reveal there.
- **Service coworkers.** A function team can own a coworker that serves a company-wide channel, e.g. IT in `help-it` or Legal in `ask-legal`. It's owned and configured from its home channel like any other.
- **Limits.** Soft cap of about 3 coworkers per home channel, to prevent clutter.
- **Owner leaves or loses admin.** The coworker is paused until a channel admin or system admin takes ownership. This mirrors Mattermost disabling bots whose owner is deactivated.
- **Triggers.** People talk to coworkers in Mattermost (mention, DM, slash command, approval buttons). Runs can also start from webhooks, Redmine polling or schedules. Results always land in Mattermost.

## Considered options

- **One coworker per channel, created automatically.** Rejected. Most channels wouldn't use it, and every one would need a configuration and an owner. It creates clutter with nobody accountable.
- **One coworker per department.** Rejected. Engineering alone has 100 teams with different repos, projects and instructions. Its scope would be the union of all of them, which governs badly. In shared channels the audience rule would cut it back down anyway.
- **One company-wide coworker.** Rejected. It's generic, has no team context, and has no single owner.
- **Mattermost teams as the anchor.** Rejected. There are only two, and they're workspaces.
- **Mattermost user groups as the anchor.** Not available: none exist, and the feature needs a licence.
- **Any channel member can create a coworker.** Rejected. It invites clutter, and ownership is unclear. The channel admin already exists in every team channel and maps to the team lead.

## Consequences

- **The number of coworkers is a governance question, not a scaling one.** A coworker is a configuration record plus a bot account, and the runtime is shared. We expect tens up to about 300 team coworkers plus a handful of service coworkers.
- **The setup flow must check channel-admin status live** in Mattermost, not trust a cached copy.
- **Service coworkers in large channels can reveal very little.** With about 3,000 people in the audience, only content everyone may see is allowed. Their usefulness comes from their instructions and from public knowledge.
- **Mattermost holds no team-to-repo or team-to-project mapping.** Gitea team names happen to match channel names, but Redmine projects are per department. Each coworker's scope is configured explicitly by its owner, and matching names are only suggestions.
