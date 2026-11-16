# P8-04: `list_docs`: the wiki's pages with their last update

**Phase:** 8, Questions from the data · **Status:** doing · **Depends on:** P1-06
**References:** [kraki-questions.md](../research/kraki-questions.md) questions 3, 4; ADR 0006 (off-limits book), ADR 0008 (freshness)

## Goal

"Which runbooks haven't been reviewed in a year?" and "what policies do we have?" are questions about the wiki as a whole. `search_docs` returns at most 10 hits, but there are 21 runbooks. Seven of them haven't changed in over a year, and the identity runbook still sends people to the decommissioned dc1.

## Tasks

- [x] New tool `list_docs`: the wiki's pages, optionally only those whose title contains some text (`title_contains: "Runbook"`) or of one book. For each it returns the title, book, page id and last update, but no content (`read_doc` gives that).
- [x] Up to 100 pages, oldest update first when asked (`sort: oldest`), so stale pages come first.
- [x] The off-limits book stays out: not even its titles (ADR 0006).
- [x] Each page's source has its update date, so the freshness check marks stale ones.
- [x] Wired like every tool: gateway mapping, the wiki scope, a progress label, its plain words.

## Done when

- "Which runbooks haven't been updated in over a year?" names identity, data-platform and observability (among the seven), from one call.
- Eval case Q4 passes.
