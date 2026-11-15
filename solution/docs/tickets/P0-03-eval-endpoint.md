# P0-03: Eval endpoint: signed eval context and x_agent report

**Phase:** 0, Walking skeleton and eval harness · **Status:** done · **Depends on:** [P0-01](P0-01-rust-workspace.md)
**References:** ADR 0005

## Goal

promptfoo can tell the agent who is asking, where and which coworker, in the eval environment only, and gets back a structured report of what the agent did.

## Tasks

- [x] Accept the eval context `{coworker, requester, channel}` as a base64url JSON `X-Eval-Context` header, only when `X-Eval-Context-Signature` is a valid HMAC-SHA256 of that header value with `EVAL_CONTEXT_KEY` (signing the header bytes avoids JSON canonicalisation).
- [x] Refuse `x_context` with 403 when the key is not configured or the signature is wrong; refuse to start when `EVAL_CONTEXT_KEY` is set and `PLATFORM_ENV=production`.
- [x] With `X-Eval: 1`, return `x_agent: {tool_calls, sources, proposed_actions, guardrails, config_version, trace_id}` (empty lists for now).
- [x] Continue the caller's `traceparent` so promptfoo and agent spans share one trace.

## Done when

- Unit tests: valid signature accepted; missing or wrong signature rejected; production start-up check fails with the key set.
- A request with `X-Eval: 1` returns all `x_agent` fields.
