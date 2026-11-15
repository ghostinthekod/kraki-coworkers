# P4-02: /kraki setup flow

**Phase:** 4, Config and setup · **Status:** done · **Depends on:** [P4-01](P4-01-config-storage.md), [P3-03](P3-03-replies-and-smoke.md)
**References:** ADR 0002, ADR 0004

## Goal

A channel admin creates and manages a coworker in Mattermost.

## Tasks

- [x] `/kraki create|edit|pause|transfer|delete` (the command is `/kraki`, not `/coworker`: decided 2026-11-14).
- [x] Live channel-admin check; dialog; setup card; scope dropdowns limited to the owner's access; co-owners.

## Done when

- A channel admin creates a working coworker without help.

## As built (2026-11-14)

- **Service:** `coworker-setup` (`crates/setup`), Compose service `setup`. Mattermost calls it on the internal network for the slash command (`/slash`), dialogs (`/dialog`) and setup-card buttons (`/action`). `cargo xtask bootstrap` registers `/kraki` in every team, allows the host `setup` in `AllowedUntrustedInternalConnections`, and writes the commands' tokens and a signing key to `.env`.
- **Commands:** `create`, `list`, `show`, `history`, `edit`, `scope`, `pause`, `resume`, `owners`, `transfer`, `delete … confirm`, `help`. The coworker name is optional in its home channel when it has only one.
- **Who may do what**, checked live in Mattermost on every request and again when a dialog is submitted:
  - create: a channel admin of the channel, or a system admin; at most 3 coworkers per channel;
  - edit, scope, pause, resume: the owner, co-owners, a channel admin of the home channel, a system admin;
  - owners, transfer, delete: the same without co-owners.
- **Create:** a dialog (template, name, mention name, description, team instructions). Setup creates the bot, adds it to the team and the home channel, makes its token (into the `bot-tokens` bucket), saves version 1, and the new coworker posts its **setup card** with Edit instructions, Choose what I read and Pause buttons. The connector starts listening within seconds, with no restart.
- **First scope:** wiki, the home channel, and code if the template needs it and the owner has a Gitea account. More through `/kraki scope`.
- **Scope dialog:** checkboxes for wiki and code; multi-selects for Redmine projects and other channels. The options are what the *editor* can access, looked up live as them (Redmine with Switch-User, Gitea by email, Mattermost membership), plus what is already in scope. On save, anything new must be something the editor can access. Off-limits items never appear.
- **Reading is not answering:** adding a channel to scope lets the coworker read it; to answer there, that channel's admin adds the bot with `/invite` (ADR 0002). Setup tells the editor so.
- **Every change** is a new version (ADR 0015) with a one-line note, posted by the coworker in its home channel.
- **Transfer** checks scope again for the new owner and drops what they can't access (the note says what).
- **Delete** saves a deleted version, then revokes the bot's tokens and deactivates it.
- **Dialog state and button context are signed** (HMAC, `SETUP_STATE_KEY`): a submission can only finish a dialog setup opened, for the person it was opened for.
- **Checked:** `cargo xtask smoke-setup`, through real Mattermost: 25 of 25 checks (refusal for a member, create through the dialog, the save check, the setup card, an answer from the new coworker, co-owners, pause and the paused note, edit, scope limits, history, delete). Unit tests for the signed state, mention names and multi-select values.

## Known gaps

- **In the seed, `admin` is the channel admin of every team channel**, so only `admin` can create coworkers until real team leads are made channel admins. The test uses `admin` to create and an ordinary member as co-owner.
- **Mattermost dialogs cap a textarea at 3,000 characters.** The store accepts 4,000; longer instructions keep their text in the edit dialog and can be changed only in the console (ADR 0004).
- **Nightly scope re-check** (ADR 0004) isn't built; scope is checked on every change and on transfer.
- **Joining other channels** is the other channel's admin's `/invite`; there's no approval request flow.
