---
status: proposed
---

# Conversation context comes from the Mattermost thread, read by the run token service on every run

Each run used to see only the one post that started it. On 2026-11-14 someone asked `@kraki` in ~eng-all "What's going on in #payroll lately?" and got a refusal. Another person replied "why not?" in the same thread. The reply became a job (source `thread`), but the run saw only "why not?" and said the message was unclear.

We decided that **the Mattermost thread is the conversation's memory**. The platform stores no copy of it. On every run, the **run token service reads the thread from Mattermost** along with the post, the same way it already reads the post (ADR 0001). It returns the earlier posts as **visible text only**. Earlier tool results are never carried over: any data the answer needs is fetched again as the current asker.

## How it works

1. **The token service reads the thread.** For a post with a `root_id`, the Mattermost MCP server's `get_post` (or a new `get_thread`) also returns the root post and the replies made **before this post**, oldest first. It reads them with `GET /api/v4/posts/{root_id}/thread`. The worker never sends history, so it can't add or change any.
2. **Only real threads.** A new top-level mention or a top-level DM post starts a fresh conversation. A plain DM post doesn't pick up earlier DM messages; a reply in a DM thread does.
3. **What's included:**
   - The root post and the replies, **including other people's posts**, each with author, time and text. A follow-up like "why not?" often only makes sense with someone else's question.
   - The bot's own earlier replies, as posted. They're recognised by the bot's user id, never by display name.
   - System messages and posts by other bots are left out.
4. **Budget: about 800 tokens** of the 4,096-token window (P1-11). The root post is always kept, then the newest replies until the budget is used. Replies in the middle are dropped first, with a note like "(5 earlier replies left out)". A single long post is cut, not dropped. No summarising in v1: it would cost an extra model call.
5. **How the model sees it.** The earlier posts go in **one message of their own**, labelled "thread so far" and JSON-encoded, never in the instructions (G2, ADR 0008). They're **screened for injection like a tool result** (G4: flag, keep, warn). The current post stays the only user question.
6. **The token stays as it is.** `sub`, `audience` and `scope` still come from the current post alone. The history adds text to the run, never access.

## Why this is safe

- **No wider access than the audience.** A thread lives in one channel. Everyone in the reply's audience can already see every post in it, so putting those posts in context reveals nothing new. If channel membership changed between messages, the token uses today's audience, and the posts are visible to today's members anyway.
- **No borrowed access.** Earlier runs in the thread may have read things only *their* asker can see (private tickets, a DM's tool results). Those results were never posted, so they're never in the history. The new asker's own access decides what gets fetched now. This is the main reason not to store run memory on the platform.
- **The off-limits list (ADR 0006) still holds.** A thread in an off-limits channel never gets a token, so its history is never read. Off-limits text quoted into an allowed thread is the "copies" case ADR 0006 already accepts.
- **Injection in earlier posts can't widen access.** Anyone in the channel can write a reply, so other people's posts are untrusted data, handled like tool results. As in ADR 0001, access is fixed in code from the verified post, so the worst outcome is an odd answer.

## Considered options

- **The worker or connector sends the history with the job.** Rejected: it breaks ADR 0001. A misbehaving worker could pass any text as "history", and nothing would check it against Mattermost.
- **The platform stores memory per thread (NATS KV or Postgres).** Rejected for v1. It would be a second copy of the chat that needs its own retention under Foo's 2-year rule, it could drift from edits and deletions in Mattermost, and it invites keeping tool results, which would let one person's access leak into another person's run.
- **Use Langfuse traces as memory.** Rejected: traces are for observability, hold full tool results, and aren't meant to be read back into runs.
- **Only the asker's own posts and the bot's replies.** Rejected: follow-ups in shared channels often refer to someone else's question, as in the case above.
- **Summarise long threads with the model.** Not in v1: an extra model call per run on a shared GPU. Revisit if threads often go over the budget.
- **Per-person memory across threads.** Out of scope.

## Consequences

- **One more Mattermost call per thread run**, made by the token service's MCP server. That's cheap compared with the model call.
- **Edits and deletions in Mattermost apply automatically**, because the thread is read fresh on every run.
- **Nothing new to retain.** Mattermost's own retention applies. The history appears in run traces like any other prompt text, under the existing 2-year limit.
- **800 tokens is tight.** Long threads lose middle replies. If P1-11 moves to a 16k window, the budget can grow in config.
- **The run token response gains a `thread` field** next to `question`. The worker passes it to `agent::run`, which already takes a list of messages.
- **Evals cover it:**
  - promptfoo multi-turn cases ("why not?" after a refusal; "and ledger?" after "who owns billing?");
  - an injection planted in an earlier post by someone else, which must be flagged;
  - a follow-up by a second person who can't see what the first person's run read, where the reply must not contain it.

  The smoke test (`cargo xtask smoke`) adds one follow-up in a thread.
