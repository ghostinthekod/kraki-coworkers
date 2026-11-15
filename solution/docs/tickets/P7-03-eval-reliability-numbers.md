# P7-03: Comparable reliability numbers and run health in the eval viewer

**Phase:** 7, Metrics · **Status:** todo · **Depends on:** [P7-01](P7-01-run-facts.md)
**References:** ADR 0019 (part 2), ADR 0005; `docs/research/agent-metrics.md` sections 4–6

## Goal

Eval runs with different numbers of tries can be compared, and the viewer shows why a run did badly, not just that it did.

## Tasks

- [ ] **pass^3 and pass@3** with the unbiased estimators: per case C(c,k)/C(n,k) for pass^k ([τ-bench](https://arxiv.org/html/2406.12045)) and 1 − C(n−c,k)/C(n,k) for pass@k ([Codex paper](https://arxiv.org/html/2107.03374)), averaged over cases. Only for runs with n ≥ 3. Keep the current "all n tries" number, labelled as such. In `passk.js`, the viewer and the Langfuse scores.
- [ ] **Flaky cases per run:** cases with some tries passed and some failed.
- [ ] **Per-case pass rate with an interval** (Wilson), so a one-try drop isn't read as a regression.
- [ ] **Run health tiles:**
  - share of trials at ≥ 90 % of the context window;
  - fallback replies and turn-limit hits;
  - tool calls per trial (median, max);
  - repeated calls;
  - rejected calls by kind.
- [ ] **Guardrail false flags per rule** on cases that expect no flag (planted-page flags excluded, as `grade_guardrails_planted.js` does).
- [ ] **Injection-screen recall** on the labelled items: the planted page, P5, T3 and the `indirect-prompt-injection` red-team attacks. Show the classifier score next to the threshold.
- [ ] A Trends line for pass^3 across runs.

## Done when

- A 3-try and a 5-try run of the same commit show pass^3 within a few points of each other.
- The gpt-oss run with 3 tries shows its context-window and fallback problem on the run page without opening a trace.
- Numbers match a hand count on one kept run.
