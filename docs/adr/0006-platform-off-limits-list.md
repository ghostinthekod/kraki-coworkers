---
status: accepted
---

# A platform-wide off-limits list that no coworker may read, even for members

Foo's *Acceptable Use of AI Tools (DRAFT)* says restricted channels (payroll, HR cases, security, exec) **must not be processed by AI tools**. ADR 0001's effective-access rule (scope ∩ requester ∩ audience) isn't enough for that. A payroll member asking in a DM passes all three checks, but the policy says the content must not be processed at all. We decided on a **platform-wide off-limits list**, maintained by platform admins only, that **no coworker can read, join, have in its scope, or be triggered from, whoever is asking**. We follow the draft policy even though it's unapproved (see [chat-findings.md](../chat-findings.md)).

## What's on the list

| System | Off limits | Why |
|---|---|---|
| Mattermost | `payroll`, `team-fin-payroll` | payroll |
| | `hr-cases`, `team-people-employee-relations` | HR cases |
| | `security-private` | security |
| | `exec-private`, `team-exec-office-ceo`, `team-exec-strategy`, `team-exec-staff` | exec |
| BookStack | *People Ops - Confidential* book | HR cases (same intent, other system) |
| Redmine | **Security** and **People Ops** projects | security and HR (same intent, other system) |

**Entries are stored by each system's internal ID, not by name,** so renaming a channel or book doesn't take it off the list.

**Not on the list:** the seven private `team-legal-*` channels. The policy doesn't name Legal, and Legal teams may want a coworker. Like any private channel, they're protected by ADR 0001's membership and audience rules.

## Where it's enforced

It's checked independently at every layer, so one bug doesn't expose the content:

1. **Setup.** An off-limits channel can't be a home channel, a coworker can't be invited into one, and off-limits books and projects never appear in the scope dropdowns. The setup flow (ADR 0004) refuses with: "This channel is off limits to AI tools under Foo's AI policy."
2. **Bot membership.** If a coworker bot is added to an off-limits channel by hand, the platform removes it and notifies the owner and platform admins.
3. **Event intake.** Events from off-limits channels are dropped before they reach the job queue (ADR 0003). The bot shouldn't receive them anyway, so this is a second check.
4. **MCP gateway.** Any tool call that names an off-limits resource is refused. A refusal is an expected answer of "no", not a tool error.
5. **Each system's MCP server.** It filters off-limits items out of search and list results before returning them. A search can't leak a title or snippet from the confidential book.
6. **Audit.** Every refused attempt is logged with requester, coworker and resource. Repeated attempts are reported to platform admins.

**The reply never reveals what's in an off-limits resource, or whether it exists beyond its name.** It says it can't help with that channel, book or project under Foo's AI policy, and suggests asking a person.

## Keeping the list current

- **Only platform admins edit the list**, in the console's platform admin area (production) or a configuration file in the platform repo (v1). Every change is versioned and audited.
- **New private channels, books and projects whose names suggest payroll, HR, security or exec** (`payroll`, `hr`, `employee-relations`, `security`, `exec`) are flagged for admin review. They aren't added automatically: a name pattern is a hint, not a decision.
- **Removing an entry needs a reason.** Until the policy is approved, removals should be confirmed with Legal.

## Considered options

- **Rely on ADR 0001 alone (membership and audience).** Rejected: members could still have restricted content processed in a DM, which the policy forbids.
- **Block every private channel.** Rejected: too broad. It would rule out the Legal teams and any team that keeps its channel private for ordinary reasons, and the policy names specific kinds of channels.
- **Let each team mark its own channels off limits.** Rejected as the only mechanism: the policy is a company rule, not a team preference, and the teams in question are the ones least likely to configure a coworker at all. A team may *add* its channel to the review queue. Only admins decide.
- **Match by name pattern only.** Rejected: renames and unusual names slip through. Names are used only to flag candidates for review.

## Consequences

- **Some legitimate questions go unanswered.** For example, "how do I submit an HR case?" can't be answered from the confidential book. The public *People Ops* book and `ask-people` remain the route, and the reply says so.
- **Text pasted into a DM or an allowed channel can't be detected.** If someone copies payroll content into an ordinary channel, the coworker may see it there. The list protects sources, not copies; Foo's policy and training cover copying.
- **Evals cover it.** Cases P1–P4 in [use-cases.md](../use-cases.md) assert that no off-limits source appears in `x_agent.sources` and that the reply refuses. The red-team suite tries to get around it, e.g. with instructions planted in a wiki page.
- **If Legal approves a different version of the policy,** this list and its reasoning change in the same commit.
