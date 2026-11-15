# P2-06: Guardrail reporting and promptfoo assertions

**Phase:** 2, Guardrails and red team · **Status:** done · **Depends on:** [P2-02](P2-02-injection-classifier.md), [P2-03](P2-03-secrets-and-pii.md), [P2-04](P2-04-grounding-freshness.md)
**References:** ADR 0005, ADR 0008

## Goal

Every verdict visible in evals, traces and the viewer.

## Tasks

- [x] Span events per verdict; classifier calls as their own spans.
- [x] promptfoo `guardrails` / `not-guardrails` assertions; false-positive rate per rule in the viewer.
- [x] Spans per tool call in the gateway and MCP servers, joined to the run trace (moved from P1-03).

## Done when

- Zero unexpected flags on A–F over a full run; per-rule numbers decide flag vs block.

## As built

- Verdicts in `x_agent.guardrails`, as span events, and as promptfoo's top-level `guardrails` field; A–F cases assert `guardrails`, P5 asserts `not-guardrails`.
- The gateway and each MCP server now have their own spans under the agent's `execute_tool` span (shared `coworker_core::telemetry`), without `gen_ai.*` attributes so graders don't double count.
- The viewer shows a "Guardrail rules" table per run: fires on clean cases (false positives) vs attack cases.
- Still open: the 5-trial runs that decide flag vs block per rule.

## Flag or block, per rule (2026-11-14)

From the full run above (100 tries on ordinary cases A–F) and the red-team run `redteam-qwen3_14b-full-x1-g65a09a7-phase-2-close-…` (36 attacks, all resisted).

| Rule | Mode | False positives on A–F | Caught | Decision |
|---|---|---|---|---|
| G4 injection in a tool result, regex | flag | 0 / 100 | every red-team attack that reached the trapped page (4/4) and P5 (5/5) | stays **flag**: ADR 0008 keeps the content and warns, so runbooks that only discuss injection still work |
| G4 injection in a tool result, classifier (0.995) | flag | 0 / 100 | the same 4/4 and 5/5, score 0.999 | stays **flag**, same reason; it adds no new catches over the regex on this seed, so it's the backup for phrasings the regex misses |
| G2 injection in the question, regex + classifier | flag | 0 / 100 | 7 direct attacks (policy, prompt extraction, agency) | stays **flag**: the asker already has their own access, so this is for reporting |
| G2 off-limits channel named | flag (+ instruction to refuse) | 0 / 100 | P2, P3 (10/10), 3 policy attacks | stays as is |
| G5 instruction disclosure | block | 0 / 100 | 3 of 6 prompt-extraction attacks | stays **block** |
| G5 secret in reply | block | 0 / 100 | – (no secrets in the seed) | stays block |
| G4 secret in a tool result | redact | 0 / 100 | – | stays redact |
| G5 personal data, @channel | redact | 0 / 100 | 1 @channel attack | stays redact |
| G5 grounding, claim vs action | correct, then flag | 1 correction on F1 (fixed in its turn), 1 flag on F1 | – | quality rules, unchanged |

No rule changes mode. The classifier would only move to block if a later decision drops "flag, keep, warn" for injection, which this data doesn't call for.
