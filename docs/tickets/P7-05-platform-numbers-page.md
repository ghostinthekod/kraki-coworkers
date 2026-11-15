# P7-05: Platform numbers page in the auditor

**Phase:** 7, Metrics · **Status:** todo · **Depends on:** [P7-02](P7-02-run-finished-event.md), [P3.1-02](P3.1-02-alerts-page.md)
**References:** ADR 0019 (part 3), ADR 0014; `docs/research/agent-metrics.md` sections 6–8

## Goal

Platform admins see how the coworkers are doing in production, on a page next to the alerts, from SQL over `run_metrics` and the audit log.

## Tasks

- [ ] **Answers:** runs per day; the share ending as answer, refusal, fallback, failed, expired or timeout, per coworker. Fallback, failed, expired and timeout together are the **degraded-answer rate**.
- [ ] **Time:** queue wait, time to first progress step, run time and time to answer, as p50 and p95 per day.
- [ ] **Context pressure:** the share of runs at ≥ 90 % of the window.
- [ ] **Ticket drafts:** proposed, approved, rejected, expired and failed, and the median time to decision, from the `proposal_*` and `write_*` audit events.
- [ ] **Use:**
  - runs per coworker per day;
  - distinct requesters per week, as a count only;
  - home channel vs other channels;
  - the follow-up share.
- [ ] **Stale pages cited most** in the last 30 days, with links, as a "fix this first" list for doc owners.
- [ ] Same sign-in and look as the alerts page (ADR 0014). No per-person tables or rankings.

## Done when

- After the smoke tests, the page shows their runs with the right outcome and timings.
- A seeded week of `run_metrics` rows (test fixture) renders every section, and the p95 values match a hand calculation.
