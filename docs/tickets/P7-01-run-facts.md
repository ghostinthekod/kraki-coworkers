# P7-01: Facts about each run on the trace and in the run report

**Phase:** 7, Metrics · **Status:** todo · **Depends on:** -
**References:** ADR 0019 (part 1), ADR 0016, P1-11; `docs/research/agent-metrics.md` sections 4 and 7

## Goal

Every run records why it might have gone wrong, on its trace and in `x_agent`, so Langfuse shows it per run and evals can grade it.

## Tasks

- [ ] **Context pressure.** The largest `input_tokens` over the run's model calls, and the model's window. Pass the window to the agent from config, not from xtask. Span attributes `coworker.context.max_input_tokens`, `coworker.context.window`; the same two fields in `x_agent`. This is P1-11's first task.
- [ ] **Turn-limit hit.** `coworker.turn_limit_hit` and an `x_agent` field, instead of the `warn!` line only.
- [ ] **Tool use.** On `invoke_agent`: `gen_ai.invoke_agent.tool_calls` and `gen_ai.invoke_agent.inference_calls` as counts, plus `coworker.tool_calls.repeated` (same tool and arguments as an earlier call in the run).
- [ ] **Why a call was rejected.** The gateway's rejection reason split into kinds (`permission`, `off_limits`, `unknown_tool`, `invalid_args`), so a correct denial and a model mistake can be told apart.
- [ ] **Timing.** On the `worker job` span: `coworker.queue_ms` (worker start − JetStream's `published` time) and `coworker.first_step_ms` (first progress step − post `create_at`).
- [ ] **Outcome.** `coworker.outcome` on `invoke_agent`: `answer`, `refusal`, `fallback`, `timeout`.
- [ ] Use the GenAI names from `semantic-conventions-genai` where one exists (ADR 0019).

## Done when

- A trace in Langfuse shows the fields above, and an eval run file has them in each trial's `x_agent`.
- A unit test fills each field for a fake run: one that hits the turn limit, one with a repeated call, one with a rejected call of each kind.
- Evals give the same results as before. Only new fields are added.
