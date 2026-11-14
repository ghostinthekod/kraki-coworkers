# P0-05: promptfoo suite, first cases, run files and Langfuse publishing

**Phase:** 0, Walking skeleton and eval harness · **Status:** done · **Depends on:** [P0-03](P0-03-eval-endpoint.md), [P0-04](P0-04-observability-profile.md)
**References:** ADR 0005, use-cases.md

## Goal

The eval suite runs inside Compose against the agent, keeps every run as a file, and publishes verdicts and scores to Langfuse on the same traces.

## Tasks

- [x] Add `evaluation/eval-harness/promptfooconfig.yaml`: `http` provider to the agent with `X-Eval: 1`, signed `x_context` (via a small JS provider hook), `transformResponse` to `{output, guardrails, metadata.x_agent}`, OTLP tracing, `repeat: 5`.
- [x] Write cases **A1** and **B1** from `use-cases.md` with outcome, grounding and reply graders (they are expected to fail until phase 1).
- [x] Add a `promptfoo` one-off Compose service (observability profile) and a script that stores results as `evaluation/eval-results/runs/eval-<model>-<date>-<random>.json`.
- [x] Add the publishing script: promptfoo spans per test case and grader, trial and run scores (pass, per metric, pass rate, pass@k, pass^k), dataset and experiment.
- [x] Gitignore `evaluation/eval-results/`.

## Done when

- One command runs the suite; the run file appears in `evaluation/eval-results/runs/`.
- In Langfuse, each trial is one trace containing promptfoo's spans, the agent's spans and one evaluator span per grader; run scores are on the session.

## Notes

- promptfoo is in its own `eval` profile, not `observability`, so `up` never starts a run.
- It must be started with `docker compose run --use-aliases`, otherwise the Collector cannot reach `promptfoo:4319` and trajectory/semconv graders see no spans.
- Signing uses promptfoo script variables (`var_eval_context.js`, `var_eval_signature.js`); Nunjucks filters are not applied to provider headers.
