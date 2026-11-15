# P1-09: Reply envelope and message rendering

**Phase:** 1, Read-only coworker · **Status:** done · **Depends on:** [P1-08](P1-08-tools-and-sources.md), [P0-02](P0-02-local-model.md)
**References:** ADR 0008

## Goal

The model answers in a JSON envelope; the agent renders the message.

## Tasks

- [x] JSON schema `{answer, cited_sources, named_entities, needs_approval}` via structured output.
- [x] One retry on invalid or empty envelope, then the fallback reply.
- [x] Render links from cited source records and add freshness notes from `stale`.

## Done when

- Fallback rate under 5% of trials; no rendered link that is not a source.

## As built

- Tool turns run without a schema, then one final turn asks for the envelope with no tools (qwen3 stops calling tools when a schema is forced).
- The renderer removes model-written links and "Sources:" lines and adds links only from cited sources.
