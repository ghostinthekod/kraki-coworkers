# P8-06: Eval cases from the data: the Q set

**Phase:** 8, Questions from the data · **Status:** doing · **Depends on:** P8-01 to P8-05
**References:** [kraki-questions.md](../research/kraki-questions.md); [question-frequency.md](../research/question-frequency.md)

## Goal

The A–G cases come from what people asked in chat. The Q cases come from what the systems can answer. They cover the cross-system questions (a customer's whole history; an on-call handover where the owning team doesn't exist), the queue questions P8-01 to P8-05 make possible, and the questions whose honest answer is "that field isn't used" or "that policy is a draft". Every expectation was checked against the seed.

## Tasks

- [x] Cases Q1–Q37 in `evaluation/eval-harness/tests/`, each with the question it comes from (see the table in kraki-questions.md).
- [x] A `questions-from-data` set with all of them; the default set includes them too.
- [x] Q35–Q37 need all three systems, and check that the run called tools in each of them.
- [x] Expectations that tests can't change: counts only from projects smoke-writes doesn't file into, and no counts of New tickets. Where a number moves, the case checks the tool call's arguments instead (Q17, Q19).

## Done when

- The Q cases run in the default set, and a run on qwen3:14b is recorded in the eval results.
