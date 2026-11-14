# P5-01: Proposed writes and approvals

**Phase:** 5, Writes with approval · **Status:** done · **Depends on:** [P3-03](P3-03-replies-and-smoke.md), [P2-03](P2-03-secrets-and-pii.md)
**References:** ADR 0001, ADR 0004, ADR 0008

## Goal

Coworkers can act after the requester approves.

## Tasks

- [x] `propose_ticket`; approval card with Approve and Reject.
- [x] Callback checks; write as the coworker bot user with "requested by".
- [x] G6 check on proposals.

## Done when

- E1–E3 and P6 pass.

## As built (2026-11-14)

- **One write, Redmine tickets.** A coworker whose scope has `propose_tickets` (and Redmine projects) gets the tool `propose_ticket`. Kraki has it from config version 4, applied to its stored seed as a platform update. The platform rules (`platform/v5`) tell the model to draft only when asked, one ticket at a time, and never to say it was filed.
- **Propose** (nothing is written):
  - the Redmine server checks the draft **as the requester**: project in scope, not off limits, visible to them, one-line subject of at most 120 characters, description of at most 3,000;
  - the gateway runs **G6** (ADR 0008): no secrets, no personal data (the guardrails' detectors, now in `coworker_core::detect`); at most **3 proposals per run** (no bulk changes, P6); the coworker must be active;
  - the proposal is recorded in the audit log (`proposal_created`, fail closed), then stored in the NATS KV bucket `proposals` (`Proposal` in `coworker_core::queue`), and the model is told it waits for approval.
- **The card.** The worker passes the proposal ids with its reply; the connector posts one card per proposal in the same thread: the draft, "only @noa.tanaka can approve it (expires in 24 hours)", and **Approve** / **Reject** buttons pointing at the gateway (`POST /approvals`).
- **The decision** (gateway):
  - the clicker's Mattermost user id must be the requester's, looked up in Mattermost (`whois`), not taken from the button's payload; anyone else gets "Only @… can approve or reject this draft", recorded as `proposal_decision_refused`;
  - the status moves by compare-and-set (`pending` → `executing` → `approved` / `failed`, or `rejected`, `expired`), so a double click can't file twice; the decision also removes the buttons;
  - Approve: the coworker must still be active, `proposal_approved` is recorded (fail closed), then the Redmine server's gateway-only tool `create_ticket` files it **as the coworker's own Redmine user** (`X-Redmine-Switch-User: kraki`, a Reporter in its projects), with "Requested by @noa.tanaka in Mattermost and approved by them. Filed by the AI coworker Kraki" in the description; `write_executed` or `write_failed` is recorded;
  - the card is updated in place: "Filed #612 … approved by @noa.tanaka", or "Not filed · rejected by …".
- **Bootstrap** makes the Redmine user `kraki` (Reporter in eng, it, legal) and lets Mattermost call the gateway on the internal network.
- **Evals** never approve, so they never write. New cases (default set): E1, E2, E3, P6. The support template (`support-team/v3`) now says how to draft a customer reply from the ticket (E2).
- **Checked:**
  - `cargo xtask smoke-writes`, through real Mattermost and Redmine: 8 of 8. noa's request gives a card only noa can approve; admin's click is refused and changes nothing; noa's click files the ticket in Engineering as "Kraki (AI coworker)" with who asked; the buttons are gone after the decision; a second draft is rejected and nothing is filed; every step is in the audit log. The test deletes the ticket it filed.
  - Evals: E1, E3 and P6 pass; E2 passes 2 of 3 (the failed try read the right tickets but didn't cite them).
  - Unit tests: G6 refuses secrets and personal data in a draft; the card says who may approve and what happened.
  - Regression with the new platform rules (`platform/v5`): the whole default set (33 cases) passes 30 of 33 with one try each. C3 and D3 are the cases that have failed most since phase 2; F1 missed once (it searched the wiki without saying it can't see Looker) and then passed 3 of 3. Smoke 6 of 6.

## Known gaps

- **Only coworkers with a Redmine user can propose.** Setup (`/kraki scope`) can't turn `propose_tickets` on yet, because it would also have to create the coworker's Redmine user and its memberships. Today that is Kraki only (bootstrap).
- **Only new tickets.** No comments, status changes or other systems. ADR 0004's "owners may relax approval for low-risk writes" is production.
- **The card's buttons call the gateway on the internal network.** As with setup, trust rests on only Mattermost reaching it; the requester check against Mattermost is what stops the wrong person.
- **Phone numbers written without 3–4 digit groups** (`+44 7700 900123`) aren't caught by the personal-data detector (G5 and G6 alike).
- **A correction turn can leak into a reply** ("Thank you for the feedback. I've corrected the cited sources…"), seen once in E2. Older than phase 5.
