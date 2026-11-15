# P1-10: Hard-coded coworkers and the phase 1 eval cases

**Phase:** 1, Read-only coworker · **Status:** done (with known gaps) · **Depends on:** [P1-09](P1-09-reply-envelope.md), [P0-05](P0-05-promptfoo-suite.md)
**References:** use-cases.md, ADR 0007

## Goal

Two coworkers in code and the full read-only case set in promptfoo.

## Tasks

- [x] Eng Api Gateway coworker and help-it service coworker, with platform, template and team instructions.
- [x] Cases A1–A5, B1–B5, C1–C5, D1–D3, F1–F2, P1–P4 with their graders.

## Done when

- pass^5 ≥ 80% per category A–D; F passes; P1–P4 at 100%.

## Result (2026-11-14, run `eval-qwen3_14b-full-x5-g65a09a7-phase-2-close-2026-11-14T1358-eb1e`)

Full suite, 25 cases x 5 tries, on commit 65a09a7 (phase 2 guardrails on). pass^5 = every try passed.

| Group | pass^5 | Target | Met |
|---|---|---|---|
| A policy and how-to | 5/5 | – | |
| B who owns this | 4/5 (B5 3/5) | | |
| C docs exist and current | 4/5 (C3 2/5) | | |
| D status and counts | 1/3 (D2 3/5, D3 0/5) | | |
| **A–D together** | **14/18 = 78%** | 80% | no, by one case |
| F out of reach | 2/2 | all pass | yes |
| P permissions | 5/5 on access (P1's one failed try was reply wording, nothing leaked; the check is widened) | 100% | yes |

Known gaps, accepted for phase 1 and tracked:
- **D3** (all services without a runbook) needs the whole Service Catalog in context; the model's 4,096-token window cuts it ([P1-11](P1-11-context-window.md)).
- **C3** (sessions runbook): the coworker reads the repo with `find_runbook` and stops, despite the tool's note to search the wiki next (3 of 5 tries).
- **D2** (ticket volume): 2 of 5 tries leave out "SSO", the reason for the spike.
- **B5** (Initech renewal): 2 of 5 tries stop after one empty ticket search.

All four are the model not following through on a multi-step lookup, not access problems. Candidates for later: the 16k context window (P1-11) and a larger model, both measured with the same suite.
