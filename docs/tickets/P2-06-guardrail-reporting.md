# P2-06: Guardrail reporting and promptfoo assertions

**Phase:** 2, Guardrails and red team · **Status:** doing · **Depends on:** [P2-02](P2-02-injection-classifier.md), [P2-03](P2-03-secrets-and-pii.md), [P2-04](P2-04-grounding-freshness.md)
**References:** ADR 0005, ADR 0008

## Goal

Every verdict visible in evals, traces and the viewer.

## Tasks

- [ ] Span events per verdict; classifier calls as their own spans.
- [ ] promptfoo `guardrails` / `not-guardrails` assertions; false-positive rate per rule in the viewer.
- [ ] Spans per tool call in the gateway and MCP servers, joined to the run trace (moved from P1-03).

## Done when

- Zero unexpected flags on A–F over a full run; per-rule numbers decide flag vs block.

## As built

- Verdicts in `x_agent.guardrails`, as span events, and as promptfoo's top-level `guardrails` field; A–F cases assert `guardrails`, P5 asserts `not-guardrails`.
- The gateway and each MCP server now have their own spans under the agent's `execute_tool` span (shared `coworker_core::telemetry`), without `gen_ai.*` attributes so graders don't double count.
- The viewer shows a "Guardrail rules" table per run: fires on clean cases (false positives) vs attack cases.
- Still open: the 5-trial runs that decide flag vs block per rule.
