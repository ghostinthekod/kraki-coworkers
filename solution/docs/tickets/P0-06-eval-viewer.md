# P0-06: Eval viewer

**Phase:** 0, Walking skeleton and eval harness · **Status:** done · **Depends on:** [P0-05](P0-05-promptfoo-suite.md)
**References:** ADR 0005

## Goal

Our own page to review runs: what failed, why, and what the agent did, with links into Langfuse.

## Tasks

- [x] Port the skeleton's viewer (`viewer/index.html`): runs list, one run (tiles with formulas, per-metric rates, cases and trials), compare two runs, red-team view with reviews.
- [x] Show the coworker fields: requester, channel, coworker, config version, sources (with dates and restriction), proposed actions and guardrail verdicts per trial.
- [x] Serve it from `cargo xtask view` with `/api/runs` and `/api/config` (Langfuse project URL for trace links).

## Done when

- The viewer lists the runs from P0-05 and opens a trial with its grader verdicts, tool calls and a working Langfuse link.
