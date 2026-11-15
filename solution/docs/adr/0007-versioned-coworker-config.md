---
status: accepted
---

# Each coworker is a versioned config, not a system prompt

A coworker needs more than a system prompt: the tools it may call, limits, the knowledge it should look at first, answer rules, approvals, schedules and guardrails. First-party agent frameworks configure all of these as separate fields: OpenAI's `Agent`, Claude subagents with their tool allow-lists, `maxTurns` and hooks, and Mattermost's Agents plugin with *Max tool turns* and per-tool approval. Security guidance (OWASP LLM07) says the system prompt is "not a security control". We decided that each coworker is **one config record, stored as immutable versions**. Its instructions are assembled from layers, and the platform owns everything that decides what the coworker may do. Research: [agent-config-and-guardrails.md](../research/agent-config-and-guardrails.md).

## The config

| Part | Content | Who edits |
|---|---|---|
| **Identity** | display name, description | team |
| **Instructions** | three layers, assembled in this order for every run: **platform** (safety, untrusted-content policy, citation and freshness rules, refusal wording, off-limits wording), then **template** (e.g. Engineering team, Support triage), then **team** text (at most ~4,000 characters) | platform layer: platform only; template: chosen at setup, maintained by the platform; team layer: team |
| **Scope** | repos, projects, books and channels, read or read/write | team, within the owner's own access, never off limits (ADR 0002, 0006) |
| **Tools** | allow-list **derived from scope and template**, never typed by hand | nobody directly |
| **Model and limits** | model from an allowed list; max tool turns, output tokens, context tokens, run timeout, daily token budget | platform sets defaults and ceilings; team may only lower |
| **Knowledge pointers** | key wiki pages and repo files the coworker checks first, loaded when needed, not pasted into the prompt | team |
| **Answer rules** | language, length, freshness threshold; citations required and no `@channel`/`@all` (both locked) | team for the first three; rest locked |
| **Approval policy** | requester approves every write, one item per proposal, proposals expire (ADR 0001, 0004) | platform only |
| **Schedules** | time and prompt (ADR 0004) | team |
| **Guardrail settings** | per-rule mode, flag or block (ADR 0008); extra blocked topics | platform defaults; team may only make stricter |

**Rule of thumb:** teams change what the coworker *knows and how it talks*. The platform owns what it *may do* and *how that's checked*. Changing the team layer can never widen access, because access isn't decided in the prompt (ADR 0001).

## How it's used

- **Every saved change is a new version** (ADR 0004), and the coworker's home channel gets a one-line note.
- **Each run records `config_version`**, together with the platform instruction version, so an answer can be reproduced and an eval run compared like for like.
- **Team instructions are checked when saved.** No secrets (the same regex rules as the guardrails), no attempts to override the platform layer ("ignore the rules above"), and the length limit. A failed check rejects the save with the reason.
- **Instructions are assembled per run** from the config plus the run context (requester, channel, audience). Tool results stay in their own messages, labelled with their source and JSON-encoded, never pasted into instructions.
- **Templates and the platform layer are kept as code** in the platform repo and versioned there (ADR 0004).

## Considered options

- **System prompt only, edited by the team.** Rejected: limits, tools and approvals would be suggestions the model can ignore. It also mixes what the team may change with what it must not.
- **Team-chosen tool lists.** Rejected: tools follow from scope. A separate list could drift from scope or grant what scope doesn't.
- **Loosening limits per team.** Rejected for v1: one 16 GB GPU and a shared budget serve about 300 teams. Raising a ceiling is a platform-admin change.
- **Pasting knowledge into the instructions.** Rejected: it goes out of date silently, inflates every request, and hides the source date that freshness checks need. Pointers are read live through the normal tools.

## Consequences

- **The agent skeleton's compiled-in prompt, tool list and limits become config.** The loop reads a `CoworkerConfig` per run instead of constants.
- **The eval context (ADR 0005) names a coworker**, so the same suite can run against one template or one team's config.
- **The team layer is still free text placed above tool results.** It can't widen access, but it can make answers misleading. Mitigations: the save-time check, version history with comparison (console, ADR 0004), and grounding guardrails (ADR 0008).
