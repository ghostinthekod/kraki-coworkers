# P4-03: Keycloak: worker pool client and coworker pause

**Phase:** 4, Config and setup · **Status:** done · **Depends on:** [P4-02](P4-02-setup-flow.md)
**References:** ADR 0001, ADR 0010

## Goal

Workers prove they are the platform's workers with one Keycloak login, and a paused or deleted coworker gets no run tokens.

## Tasks

- [x] Keycloak in Compose; realm `foo` with clients `coworker-worker` (client credentials, 5-minute tokens for audience `run-token-service`), `run-token-service` and `coworker-console`.
- [x] Workers log in with client credentials and cache the token until it expires.
- [x] `POST /tokens` takes the Keycloak token, post id, coworker id and job id; the token service checks the token's client, that the post addresses this coworker, and that the coworker is not paused or deleted in its config.
- [x] `/kraki pause` and `delete` write the config; the connector stops creating jobs for that coworker.

## Done when

- A paused coworker can no longer get run tokens, and its next mention gets a "this coworker is paused" reply.
- A token request naming a coworker the post doesn't address is refused (403).
- A request with a Keycloak token from any other client is refused (401).

## As built (2026-11-14)

- **Keycloak 26.0.7** (Apache-2.0) in Compose, dev mode, port 8180 on the host. Realm `foo` is imported from `deploy/keycloak/foo-realm.json` on every fresh start:
  - `coworker-worker`: confidential, client credentials only, 5-minute tokens, an audience mapper for `run-token-service`; its secret is `WORKER_CLIENT_SECRET` from `cargo xtask bootstrap`;
  - `run-token-service`: bearer-only, the audience;
  - `coworker-console`: authorization code with PKCE, **disabled** until the console exists;
  - realm role `platform-admin`.
- **Workers** log in with client credentials and cache the token until 30 seconds before it expires. A 401 from the token service drops the cached token, and the job is retried as an outage.
- **Run token service** checks the worker's token itself: RS256 signature against the realm's published keys (JWKS, refetched for an unknown key id), issuer, audience `run-token-service`, expiry, and that it was issued to an allowed client (`azp`, `TOKEN_CLIENTS`, default `coworker-worker`). Keycloak unreachable: 503 (the worker waits); anything else: 401.
- **The interim `WORKER_SECRET` is gone** from the gateway, the workers, bootstrap and Compose.
- **Pause and delete:** the token service refuses a paused or deleted coworker (403) on the production path; the connector creates no jobs for a paused coworker and posts "I'm paused at the moment…" in the thread instead; a deleted coworker's bot stops listening. Evals may still run a paused coworker, so owners can test a change before resuming.
- **Checked** (`cargo xtask smoke-setup`, step 7, requests sent to the token service from inside the platform network):
  - a paused coworker: 403 "… is paused by its owner", and its next mention gets the paused note;
  - a post that doesn't mention the coworker: 403 "not addressed to this coworker";
  - a token from another client of the realm (`smoke-other-service`, made by the test, with the right audience): 401;
  - no valid token: 401.
  Smoke S1 and S3 pass through the Keycloak login. Unit tests: wrong client, wrong audience, other realm and expired tokens are refused.
