# P4-03: Keycloak: worker pool client and coworker pause

**Phase:** 4, Config and setup · **Status:** todo · **Depends on:** [P4-02](P4-02-setup-flow.md)
**References:** ADR 0001, ADR 0010

## Goal

Workers prove they are the platform's workers with one Keycloak login, and a paused or deleted coworker gets no run tokens.

## Tasks

- [ ] Keycloak in Compose; realm `foo` with clients `coworker-worker` (client credentials, 5-minute tokens for audience `run-token-service`), `run-token-service` and `coworker-console`.
- [ ] Workers log in with client credentials and cache the token until it expires.
- [ ] `POST /tokens` takes the Keycloak token, post id, coworker id and job id; the token service checks the token's client, that the post addresses this coworker, and that the coworker is not paused or deleted in its config.
- [ ] `/coworker pause` and `delete` write the config; the connector stops creating jobs for that coworker.

## Done when

- A paused coworker can no longer get run tokens, and its next mention gets a "this coworker is paused" reply.
- A token request naming a coworker the post doesn't address is refused (403).
- A request with a Keycloak token from any other client is refused (401).
