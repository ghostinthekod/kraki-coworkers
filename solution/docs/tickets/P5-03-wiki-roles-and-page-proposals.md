# P5-03: Wiki read with the requester's roles, and proposed wiki pages

**Phase:** 5, Writes with approval · **Status:** todo · **Depends on:** [P1-06](P1-06-bookstack-mcp.md), [P5-01](P5-01-proposals-and-approvals.md)
**References:** ADR 0001, ADR 0006, ADR 0008; a new ADR for part B (see below)

## Goal

Two changes to how coworkers use BookStack, done in this order:

- **A. Reads.** A coworker reads the wiki with what the person asking may see, not with one shared account.
- **B. Writes.** When someone asks Kraki to "write the missing runbook", it can propose a new wiki page. The page is created only after that person approves it, and only in a holding book, never in the team's own book.

## Why

- **Reads.** BookStack can't act as a user: there is no admin "act as" header like Gitea's `Sudo` or Redmine's `X-Redmine-Switch-User`, and its API takes only the user's own token. Today one "Coworker reader" account sees every book except People Ops - Confidential, and our off-limits filter drops that book again (P1-06, ADR 0006). This is correct only because the seed has a single restricted book. A book restricted later in BookStack would be readable through every coworker until someone also changed our code.
- **Writes.** "Write the missing runbook" is common in the chat history ([chat-findings.md](../chat-findings.md), row 6). Today Kraki can only file a Redmine ticket asking someone to write it (E1).

## Background: how BookStack decides who sees what

- Access is given to **roles**, never to single users. A person sees a page if **any** of their roles may.
- A book, chapter or page can override the role defaults. A page with no rules of its own takes them from its chapter, a chapter from its book.
- The seed has 5 roles (Admin, Editor, Viewer, Public, People Ops). Only book 25, People Ops - Confidential, has its own rule: People Ops may see it, everyone else may not.

## Part A: read with the requester's roles

### Design

- **One read-only account per role.** Bootstrap creates one BookStack account for each role (`kraki-reader-viewer`, `kraki-reader-people-ops`, …), each with only that role and its own API token. With 5 roles that is 5 tokens, not one per employee.
- **Per run:**
  1. Find the requester's BookStack user by **email**. Emails are the same in all four systems; display names and slugs are never used (ADR 0001).
  2. Read their roles (`GET /api/users/{id}`). Cache them for a few minutes.
  3. Search and read with the token of each of those roles, then merge the results and remove duplicates.
- **What does not change:**
  - The coworker's scope still narrows the result to its own books.
  - In a channel, the result is still narrowed to what everyone who will see the reply may read (ADR 0001).
  - The off-limits filter stays as a second layer (ADR 0006).
- **Fail closed.** If the requester has no BookStack account, or the role lookup fails, the wiki tools return nothing and say why. They never fall back to a wider account.
- **Out of scope:**
  - **Admin** gets no reader account, so admins are answered with their other roles, or as Viewers.
  - **"View own" content**, such as someone's own drafts, is not covered. Coworkers shouldn't cite drafts anyway.
- **Rejected:** one account that sees everything, then a check of `GET /api/content-permissions/{type}/{id}` against the requester's roles before each page is cited. That would mean reimplementing BookStack's own rules (chapter and book inheritance, "view all" and "view own", Admin), any mistake would leak a page, and that one account could read everything.

### Tasks

- [ ] Bootstrap: one reader account and token per BookStack role (except Admin and Public). Store the tokens the way the other service tokens are stored.
- [ ] BookStack server: find the requester's roles by email, call with the matching tokens, merge the results.
- [ ] Fail closed on an unknown user or a failed lookup, with an audit event.
- [ ] Remove the single "Coworker reader" account once the role accounts are in place.
- [ ] Update ADR 0001's BookStack row and its "BookStack is the weak spot" consequence.
- [ ] Update P1-06's "As built" section and the architecture page.

### Done when

- A People Ops member and noa.tanaka ask the same question about People Ops content. The People Ops member gets an answer from book 25; noa gets nothing from it, not even a title. Both are new eval cases.
- A book restricted in BookStack after setup is hidden from people without the role, with no code change. This is a smoke test.
- The default eval set does no worse than before.

## Part B: proposed wiki pages

Needs part A first, and **a new ADR** extending ADR 0001's "writes as itself" rule to BookStack.

### Design

- **A separate writer account.** "Kraki (AI coworker)" has a role that may only **create** pages, and only in one holding book, "Proposed by Kraki". It may not edit or delete pages, and it may not write anywhere else. The reader accounts from part A stay read-only, so granting write access never widens what anyone can read.
- **Why a holding book.** The API can't save drafts: whatever it creates is published at once. The team that owns the service reviews the page, fixes it, and moves it into its own book. Only then is it a runbook. A bot-written credential procedure must never look official on day one.
- **Who can see the holding book.** Only the teams whose coworkers write there. A draft about api-gateway credentials must not be readable by the whole company.
- **The proposal** reuses P5-01's flow: propose, then a card in the chat with Approve and Reject, decided by the requester only, by compare-and-set, recorded in the audit log, expiring after 24 hours.
  - New tool `propose_wiki_page` (book, title, markdown). Given only to coworkers whose scope has `propose_wiki_pages`.
  - The card shows the whole page, or a collapsed preview with a link to it, so the person approves what they have read. A subject line isn't enough for a page-long procedure.
  - Approve: the gateway-only tool `create_page` calls `POST /api/pages` as the writer account. The page starts with "Requested by @noa.tanaka in Mattermost and approved by them. Written by the AI coworker Kraki; not reviewed by the owning team yet."
- **Grounded steps only.** Every step in the page must come from a source the coworker read in this run, cited inline (repo file, wiki page, ticket). A new grounding check refuses a draft whose steps cite nothing. When the sources don't hold the procedure (api-gateway rotation today: only "see `docs/credentials.md`"), the coworker says so and offers the Redmine ticket instead (E1).
- **G6 as for tickets:** no secrets, no personal data, at most 3 proposals per run, and the coworker must be active. Length limit around 10,000 characters.

### Tasks

- [ ] ADR: BookStack writes, the holding book, and the grounding rule.
- [ ] Bootstrap: the writer account, its create-only role, the "Proposed by Kraki" book and who may see it.
- [ ] BookStack server: draft check as the requester (part A), `propose_wiki_page`, and the gateway-only `create_page`.
- [ ] Gateway: a new proposal kind in the `proposals` bucket; G6 and the grounding check on page drafts.
- [ ] Connector and app: the page card (preview and link), Approve and Reject.
- [ ] Platform rules: draft a page only when asked, never claim it was published before approval, prefer a ticket when the sources don't hold the steps.
- [ ] Docs: user manual, app manual, architecture page.

### Done when

- `smoke-writes` gets a page case that runs through real Mattermost and BookStack:
  - noa's request gives a page card that only noa can approve;
  - admin's click is refused;
  - noa's Approve creates the page in "Proposed by Kraki" as the writer account, with who asked;
  - Reject creates nothing;
  - the test deletes what it created.
- New eval cases:
  - a runbook whose steps are in the repo (webhooks, `docs/runbook.md`) gives a page proposal citing them;
  - api-gateway rotation, where no steps exist, gives no page, an explanation and a ticket offer;
  - "write runbooks for all seven services" gives at most 3 proposals.
- E1, E3 and P6 still pass.
