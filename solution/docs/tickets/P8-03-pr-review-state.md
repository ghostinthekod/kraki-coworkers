# P8-03: Review state in `list_prs`

**Phase:** 8, Questions from the data · **Status:** doing · **Depends on:** P1-04, `read_pr`
**References:** [kraki-questions.md](../research/kraki-questions.md) questions 15, 16; chat intent "Can someone review this PR?" (45 posts)

## Goal

"Can someone review this PR?" is the most common request in chat. Answering "which PRs are still waiting for a review?" today takes `list_prs` and then `read_pr` on each one. Every seeded PR has a review requested from its owning team and no review yet; the list should say so directly.

## Tasks

- [x] Each `list_prs` item gets `review`: `approved`, `changes_requested`, `waiting` (requested, nobody has reviewed) or `none_requested`. It also gets `reviewers`: who was asked, a team or a person.
- [x] One reviews call per pull request, on at most the 50 listed. A failed call reads as unknown, never as "approved".
- [x] The description says to use it for "waiting on review", "has anyone approved".
- [x] Unit tests for the review summary (team request, approval after changes, no request).

## Done when

- "Has anyone approved the billing pull request yet?" answers "no, it waits for team-eng-billing" from `list_prs` alone.
- Eval case Q13 passes; D1 still passes.
