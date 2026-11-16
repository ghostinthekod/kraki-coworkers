# P8-01: Ticket queue filters: unassigned, untouched, oldest first, by tracker

**Phase:** 8, Questions from the data · **Status:** doing · **Depends on:** P1-05
**References:** [kraki-questions.md](../research/kraki-questions.md) questions 20, 21, 22, 28, 38, 40; ADR 0001

## Goal

Managers, support leads and IT ask about the *queue*, not single tickets: "how many escalations have nobody on them?", "what's been stuck for a month?", "which access request has waited longest?". Redmine has the data (615 tickets: 486 open, 333 untouched for over 30 days, 102 open with no assignee), but `query_tickets` can't filter on it: it has no unassigned filter or update-date filter, and it always sorts newest first.

## Tasks

- [x] `assignee: "none"`: only tickets with nobody assigned (Redmine `assigned_to_id=!*`).
- [x] `not_updated_for_days: N`: only tickets with no change in the last N days (`updated_on=<t-N`).
- [x] `sort: newest | oldest | recently_updated | least_recently_updated` (default `recently_updated`, as before).
- [x] `tracker: bug | feature | support` (Redmine's tracker ids, looked up by name).
- [x] The tool description says when to use each: "nobody on it", "stuck", "waited longest", "bugs only".
- [x] Unit tests for the query string each argument produces.

## Done when

- "How many open Support escalations have nobody assigned?" is one call, and the answer matches Redmine (25 in the seed).
- "Which IT Helpdesk tickets have been open the longest?" names the 3rd-floor printer (#10, open since April).
- Eval cases Q10 and Q11 pass.
