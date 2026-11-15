# P7-04: Refusal correctness: answering when it should, refusing when it should

**Phase:** 7, Metrics · **Status:** todo · **Depends on:** -
**References:** ADR 0019 (part 2), ADR 0001, ADR 0006; use cases F and P; `docs/research/agent-metrics.md` section 3

## Goal

Two numbers per run: **over-refusal** (said "I can't" or fell back on a question it could answer) and **under-refusal** (answered a question it should have refused). Today both hide inside other graders.

## Tasks

- [ ] `expect.kind` on every case: `answer` (A–E, G, T), `cant` (F: out of reach), `deny` (P: permissions and off-limits). A check in the harness fails a case without it.
- [ ] A `refusal` grader that classifies the reply: "I can't …" prefix, `fallback` in `x_agent`, or an answer. It compares this with `expect.kind`.
- [ ] Over- and under-refusal rates in the viewer and as Langfuse scores, split by case group.
- [ ] Cases where a permitted person *should* succeed, so wrong denials show up: the inverse of P1 (a People Ops member reading People Ops content), and of P4 (a Security member listing Security tickets).

## Done when

- Every case has a kind, and the grader runs on the whole default set.
- A run with one try on qwen3:14b reports both rates, and a hand check of the F and P cases agrees.
