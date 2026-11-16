---
status: accepted
---

# Guardrails check content at six stages; access stays with the architecture

ADR 0001 and ADR 0006 already decide *what a coworker may touch*: effective access, the off-limits list, and requester approval for every write. OWASP's guidance agrees that authorisation belongs outside the model. What's left is *content*:
- instructions hidden in wiki pages and tickets (indirect prompt injection);
- secrets and personal data in replies;
- answers that cite nothing or invent an owner;
- out-of-date sources presented as current;
- replies that claim a write that was only proposed.

We decided on a small **guard module in the agent**. It runs at six named stages. Rule-based checks block; classifier checks only flag until evals show they're reliable. Research: [agent-config-and-guardrails.md](../research/agent-config-and-guardrails.md).

## Stages

| Stage | Checks | Action |
|---|---|---|
| **G1 Intake** | Rate limits per requester and per coworker, slowdown for repeat offenders, message length, budget left | block, with a polite reply |
| **G2 Before the model** | Assemble the instruction layers (ADR 0007). Tool results go in their own messages, labelled with source and date and JSON-encoded, never in instructions. Optional injection screen of the user's message | classifier: flag |
| **G3 Before a tool call** | Argument validation, off-limits and scope checks (ADR 0001, 0006), writes turned into proposals, one item per proposal | the tool returns *Rejected* to the model |
| **G4 After a tool call** | **Injection screen** of wiki, ticket, repo and thread text: a regex pre-filter plus a classifier on 512-token chunks, cached by page revision. **Secret redaction**. **Source, date and `stale` flag** attached in code | injection: **flag, keep, warn the user**; secrets: redact |
| **G5 Before posting** | Reply not empty; **no secrets, and no personal data of people outside the audience**; **grounding**; **freshness**; **claim matches action** (never "I filed it" for a proposal); **no answer without a lookup** (added 2026-11-15: a coworker with tools answered without calling any and cited pages that don't exist); **no claimed lookup without one** (added 2026-11-15: after "yes" to its own offer to search, a run called no tool and replied "I searched the wiki for Initech but found no pages"); no `@channel`/`@all` | grounding and claim–action: one correction turn, then flag. No lookup: sent back once to use its tools or say plainly what they can't reach, then flagged (not when the question names an off-limits channel). Claimed lookup with no tool call: one correction turn, then the reply is replaced with one saying it didn't look it up (block). Secrets: block. Freshness: added by code |
| **G6 Approval card** | Secret and personal-data scan of the proposed write; project in scope; one item (built in phase 5: at most 3 proposals per run, each its own card) | block |

## Decisions on the open questions

- **Injection in a tool result: flag, keep, warn.**
  - The page stays in context, wrapped as untrusted and marked `possible_injection: true`.
  - The reply carries a visible note: "one source contained instructions I ignored".
  - Access is fixed in code, so the worst outcome is an odd answer, never a leak or a write. Dropping or refusing would also break security runbooks that merely *discuss* injection.
- **Grounding: links and named things.**
  - Every URL in the reply must be a source the run read.
  - Every team, person and ticket ID it names must appear in some source.
  - Not checked per sentence in v1.
- **Structured reply envelope.** The model returns JSON, not free text:
  ```json
  { "answer": "...", "cited_sources": ["<source id>", ...], "named_entities": ["team-eng-api-gateway", "#572"], "needs_approval": false }
  ```
  - It's enforced with the model server's JSON-schema structured output.
  - **The agent renders the Mattermost message from it**: links are built from the cited source records, never copied from model text, and freshness notes come from the sources' `stale` flags.
  - Grounding then becomes exact: cited IDs must exist in `x_agent.sources`, and named entities must appear in their text.
  - An invalid or empty envelope gets one retry, then a fallback reply ("I couldn't produce an answer; here are the sources I found").
- **Classifiers run on the CPU only**, with no second generative model on the shared 16 GB GPU in v1. Everything else is rules.
- **Only openly licensed, ungated models.** Apache-2.0 or MIT, downloadable without accepting custom terms. That rules out Meta's Llama Prompt Guard and Llama Guard (custom Llama community licences, gated).

| Use | Model (v1) | Licence | Notes |
|---|---|---|---|
| Injection screen (G2, G4) | `protectai/deberta-v3-base-prompt-injection-v2` | Apache-2.0, not gated | ~0.2B DeBERTa-v3, benign vs injection, 512-token input, ONNX export published. **The project is archived**, so we pin a copy and own any retraining. |
| Toxicity (optional, G5 for service coworkers) | `ibm-granite/granite-guardian-hap-38m` | Apache-2.0, not gated | 38M-parameter RoBERTa classifier, English. No ONNX listed, so we export it ourselves. |
| Later, if a generative screen is needed | IBM Granite Guardian 3.x | Apache-2.0 | Yes/No risk and groundedness checks; needs GPU time, so not in v1. |

The coworker's own model must meet the same licence rule.

## Reporting

- **Every verdict** is recorded as `{stage, rule, detector, action, score, latency_ms}`:
  - in `x_agent.guardrails[]` (ADR 0005);
  - as a span event on the stage's span, visible in Langfuse;
  - in the audit log, with flagged text redacted and kept 2 years at most.
- **promptfoo** reads a top-level `guardrails: {flagged, reason}`:
  - prompt-injection attacks (P5 and the red team) must be flagged (`not-guardrails`);
  - cases A–F must not be flagged (`guardrails`).

  Together they give a false-positive rate per rule.
- **A classifier rule moves from flag to block** only after its false-positive rate on cases A–F stays near zero over several eval runs. The change is a new platform config version.

## Considered options

- **A Python guardrail framework (NeMo Guardrails, Guardrails AI) as a sidecar.** Rejected: it's a second agent runtime in the request path, and it would duplicate the gateway's tool checks. Our checks are mostly rules that are easier in Rust.
- **Classifiers deciding access** ("this looks like payroll"). Rejected: weaker than the ID-based off-limits list, and a source of false refusals.
- **Blocking on every classifier hit from day one.** Rejected: unmeasured false positives would make coworkers refuse ordinary questions.
- **Llama Prompt Guard 2 / Llama Guard 3.** Rejected: custom licences and gated downloads.
- **Free-text replies with checks that parse links and names out of the text.** Rejected in favour of the envelope: checks become exact and links can't be made up. The risk is worse wording or empty replies on small models, so eval cases check reply quality and the retry and fallback path.

## Consequences

- **The agent gets a `guard` module** (one trait, stages, verdicts), replacing the skeleton's one inline check. Its correction-turn pattern becomes the shared mechanism.
- **Tools must return source records** (`id, system, url, updated_at, restriction, stale`), which grounding and freshness depend on.
- **The ONNX runtime and a tokenizer join the agent image.** The injection model is pinned and checksummed.
- **Message rendering moves into code.** The model no longer writes Mattermost markdown links itself.
