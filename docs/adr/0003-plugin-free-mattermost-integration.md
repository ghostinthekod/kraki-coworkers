---
status: accepted
---

# Mattermost integration without a plugin: one WebSocket per coworker bot

The agent has to start when someone @mentions a coworker, DMs it, or replies in a thread it's part of. Mattermost has no API that streams every post on the server, so only a server plugin's `MessageHasBeenPosted` hook sees everything. But a bot's own WebSocket (`/api/v4/websocket`) delivers `posted` events for every channel and DM the bot belongs to, and each coworker's bot is a member of exactly the channels it should hear. We therefore run the integration **entirely in our own Mattermost connector service, with no plugin**. It opens one WebSocket per coworker bot and does everything else through the REST API.

> **Update (ADR 0009):** the connector is a separate service from the agent workers, and the job queue is NATS JetStream instead of a Postgres table. The rest of this decision stands.

> **Update (ADR 0012):** in channels, a post is a trigger only if it @mentions the bot, also in a thread. "A reply in a thread the coworker is already part of" no longer counts. DMs are unchanged.

## How it works

- **Listening.** The connector keeps one WebSocket per coworker bot, authenticated with that bot's access token. Only one connector is active at a time (a lease in NATS KV, ADR 0009), so no WebSocket is opened twice.
- **Filtering a `posted` event.** Skip posts from bots and system messages, which prevents loops. Act only if the post @mentions the bot, is a DM to it, or is a reply in a thread the coworker is already part of. Edits are ignored.
- **Queueing.** Each trigger becomes a job on the NATS JetStream stream `RUNS`, with `<post>:<coworker>` as message id so a duplicate is dropped (ADR 0009). The bot adds a ⏳ reaction so the requester sees the request was picked up. The run token service still re-fetches the post before a run (ADR 0001).
- **Replying.** Agent workers never post. They put the reply on the `REPLIES` stream, and the connector posts it in the thread. Only the connector holds bot tokens.
- **Catching up after a dropped connection or an outage.** For each of the bot's channels, `GET /api/v4/channels/{id}/posts?since=<last seen>`. The last-seen cursor is stored in NATS KV and only moves forward after JetStream has confirmed the job, so nothing is skipped. The duplicate-dropping message id makes overlap harmless.
- **Everything else through REST:**
  - bot accounts: `POST /api/v4/bots`, using an admin token held only by the setup flow;
  - `/coworker`: a custom slash command pointing at our service;
  - setup form: an interactive dialog;
  - approvals: message buttons whose callbacks go to our service.
- **One-time admin settings:** `EnableBotAccountCreation`, `EnableUserAccessTokens`, and `AllowedUntrustedInternalConnections` so Mattermost may call our service on the internal Docker network.

## Considered options

- **Thin server plugin (`MessageHasBeenPosted`).** It sees all posts with one listener, needs no connections to manage and can't miss events. It also allows a richer interface (side panel, custom post types). Not chosen for now: it's written in Go, runs inside the Mattermost process (a bug can hurt chat for 3,000 people), is tied to server versions, and has to be uploaded into Mattermost. **Revisit** if the number of coworkers grows far beyond a few hundred or teams need that richer interface.
- **Outgoing webhooks.** Rejected. They fire in public channels only, never in DMs or private channels, and are tied to a user account.
- **Polling as the main mechanism.** Rejected. Hundreds of channels polled every few seconds is wasteful and still adds seconds of delay. It's used only to catch up after a reconnect.
- **Search for `@bot`.** Rejected. Search indexing isn't guaranteed to be immediate.

## Consequences

- **The connector manages one long-lived connection per coworker**, roughly 300 at most. That's well within what Mattermost serves for its 3,000 users, but it needs reconnect logic, catch-up and health monitoring.
- **The platform holds a Mattermost admin token** to create bots, plus one token per bot. It's stored and rotated like the other admin keys in ADR 0001, and only the setup flow can use it.
- **A post made while the connector is down** is picked up through catch-up when it (or its standby) starts, but replies are delayed. If only the agent workers or the gateway are down, jobs wait in the queue (ADR 0009).
- **Moving to a plugin later changes only how runs are triggered.** The job queue, token service, gateway and MCP servers stay the same.
