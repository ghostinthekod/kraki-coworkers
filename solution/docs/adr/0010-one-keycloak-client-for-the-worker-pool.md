---
status: accepted
---

# Agent workers log in to Keycloak as one pool client; pausing a coworker is a config setting

ADR 0001 and ADR 0004 gave every coworker its own Keycloak client, `coworker-<id>`, whose secret "the agent runtime" held. The worker used that secret to prove "I am coworker eng-api-gateway" to the run token service, and switching a coworker off meant disabling its client.

ADR 0009 made agent workers stateless: any worker runs any coworker's job. With per-coworker clients, every worker would need the secret of every coworker, about 300 secrets in each worker. That breaks ADR 0009's rule that workers hold no keys, and it makes the secrets worth stealing: each one works from outside the platform too.

We decided: **all workers log in to Keycloak as one client, `coworker-worker`.** The coworker a run is for comes from the job, and the run token service checks it against the post. **Pausing or deleting a coworker is a setting in its config**, which the run token service reads before every token.

> **Update (phase 4, 2026-11-14):** built (docs/tickets/P4-03). Keycloak runs in Compose with realm `foo`; the interim shared worker secret is gone. The run token service checks the token's signature, issuer, audience, expiry and client (`azp`) itself.

## How it works

1. A worker takes a job: post `p123`, coworker `eng-api-gateway`.
2. It logs in to Keycloak as `coworker-worker` (client credentials, token cached for its 5 minutes).
3. It asks the run token service for a token: `POST /tokens` with the Keycloak token, the post id, the coworker id and the job id. Still no person.
4. The run token service checks:
   - the Keycloak token is valid and was issued to `coworker-worker` (or, in production, any client on a short allow-list of platform services);
   - the post exists, and Mattermost says who wrote it and where (ADR 0001);
   - **the post addresses this coworker**: it mentions this coworker's bot, is a DM to its bot, or is a reply in its thread;
   - **the coworker exists and is not paused or deleted** in its current config;
   - the channel is allowed, the post is at most 24 h old, and its job isn't finished (ADR 0009).
5. Only then is the run token issued, for the post's author and this coworker.

## What a stolen secret allows

| | Per-coworker clients (old) | One pool client (now) |
|---|---|---|
| Secrets in each worker | ~300 | 1 |
| A hacked worker can get tokens for | any coworker (it holds all the secrets) | any coworker, but only for real posts addressed to that coworker, as their real author |
| A secret stolen from a worker, used from outside | works as that coworker until rotated, for each of ~300 secrets | still needs a real post addressed to a coworker; mTLS in production stops calls from outside the platform network; one secret to rotate |

The protection was never really the per-coworker secret. It is that **the person and the coworker both come from the post Mattermost holds**. The pool client only answers "is this one of our workers?".

## Pausing and deleting

| Action | Before | Now |
|---|---|---|
| Pause | disable its Keycloak client | `paused: true` in a new config version; the token service refuses (403) and the connector stops creating jobs |
| Delete | deactivate the bot, revoke its tokens, disable its client | deactivate the bot, revoke its tokens, mark the config deleted |
| Owner leaves (ADR 0002) | disable its client | pause it, as above |

A paused coworker stops at once: the next token request is refused, and jobs already running end with their current 15-minute token at most.

## What Keycloak still does

- `coworker-worker`: the worker pool's login (and, in production, one client per other platform service that calls the token service).
- `run-token-service`: the audience the worker's tokens are made for.
- `coworker-console`: people signing in to the web console (ADR 0004).
- Users and the `platform-admin` role.

`coworker-platform`, the client that let setup create and disable coworker clients, is no longer needed. Setup creates nothing in Keycloak.

## Considered options

- **Per-coworker clients, with each worker holding all secrets.** Rejected: ~300 secrets in every worker for no added protection, since the post already decides the coworker.
- **Workers fetch one coworker's secret from the secrets manager per job.** Rejected: workers still need read access to all secrets, and they briefly hold keys again.
- **The connector logs in per coworker and puts the Keycloak token in the job.** Rejected: the 5-minute token expires while jobs wait during an outage, which is the case ADR 0009 exists for.

## Consequences

- **Supersedes** the per-coworker Keycloak client in ADR 0001 and the client list in ADR 0004. Their other decisions stand.
- **The token service must read the coworker's config on every request** to check pause and delete. It already reads it for the scope.
- **The audit log names the coworker from the run token**, not from Keycloak. Keycloak's own logs show only `coworker-worker`.
- **Setup is simpler**: no Keycloak call, and one less admin credential (`coworker-platform`).
