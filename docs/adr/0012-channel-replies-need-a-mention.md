---
status: accepted
---

# In channels a coworker answers only when @mentioned, thread replies included

ADR 0003 said a coworker acts on a post if it mentions the bot, is a DM to it, **or is a reply in a thread the coworker is already part of**. In practice that is noisy. On 2026-11-14 lee.kowalski asked `@kraki who owns billing?` in ~eng-all. Later admin wrote "who are you kraki?" and "what is going on here?" in the same thread, and kraki answered both, though neither was meant for it. Any discussion under a bot's answer turns into bot replies.

We decided that **in channels, a post is a trigger only if it @mentions the bot**, whether it's a top-level post or a reply in a thread. **In a DM with the bot, every post is still a trigger**, because no one else is in the conversation.

## How it works

- **Connector filter** (`source_of`): act on a channel post only if it mentions the bot as a whole word (`@kraki`, not `@kraki2`). A DM to the bot still counts. The "thread the bot is part of" rule is removed, so the connector no longer fetches the root post to decide.
- **Run token service** (`post_checks`): the same rule, checked again on the post it reads from Mattermost. A channel post counts as addressed only if its own message mentions the bot. `root_author == bot` or a mention in the root post no longer counts.
- **Job source.** A mention inside a thread is still answered in that thread, and its history is read as in ADR 0011. The job's `source` is `mention` whether or not the post is in a thread, so the `thread` source is no longer produced. Its subject (`runs.<coworker>.thread`) stays valid, so nothing breaks.
- **Follow-ups need the mention too**, from the person who asked as well: `@kraki why not?`.

## Considered options

- **Answer every reply in a thread the bot is part of (ADR 0003, as built).** Rejected: noisy in busy channels, and it answers people who were talking to each other.
- **Without a mention, answer only the person who started the thread.** Not chosen: harder to explain ("why did it answer Lee but not me?"), and it still answers Lee when Lee is talking to a colleague. One rule for everyone is easier to predict.
- **Decide with the model whether a reply is meant for the bot.** Rejected: an extra model call per thread reply, and it would guess wrong both ways.

## Consequences

- **Predictable:** the bot speaks in a channel only when someone writes `@kraki`.
- **Follow-ups cost a mention.** People used to chat bots may forget it. The bot's replies could end with a short hint ("Mention @kraki to ask a follow-up"), to be decided after the smoke test.
- **Thread history still matters.** `@kraki why not?` sees the thread so far (ADR 0011), including other people's posts.
- **Code changes:**
  - the connector filter and the token service's `post_checks`, with their unit tests (a thread reply without a mention must be dropped);
  - the smoke test, which adds a thread reply without a mention that must get no answer.
- **Supersedes** the thread-reply trigger in ADR 0003. The rest of ADR 0003 stands.
