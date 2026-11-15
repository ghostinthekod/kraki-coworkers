# Foo agentic coworkers

A platform that lets any Foo team set up and use its own AI coworker inside Mattermost. The coworker acts in Gitea, Redmine and BookStack for the people who ask it.

## Language

### Actors

**Coworker**:
An AI agent configured and owned by one team. It has its own identity, instructions, tools and scope, and it works in that team's channels.
_Avoid_: Bot, assistant, agent (when meaning a configured instance)

**Requester**:
The person whose Mattermost post started a run. Their own access limits what the coworker may read.
_Avoid_: Caller, user (when ambiguous with the coworker's bot user)

**Owner**:
The person accountable for a coworker's configuration and behaviour. Normally the channel admin of its home channel.

**Co-owner**:
A home-channel member the owner allows to edit a coworker, except deleting the coworker or transferring ownership.

**Home channel**:
The Mattermost channel a coworker belongs to. Its members are the coworker's team.
_Avoid_: Team (when meaning a Mattermost team), workspace

**Service coworker**:
A coworker owned by one team that serves a company-wide channel, such as an IT helpdesk coworker.

**Person**:
One human employee, linked to their accounts in every system.
_Avoid_: Account, user (an account is one system's record of a person)

### Permissions

**Coworker scope**:
The resources a coworker's team allowed it to use, and with which access (read or write).
_Avoid_: Permissions, allow-list

**Audience**:
The people who will see a coworker's reply: the channel's members, or only the requester in a direct message.

**Off-limits list**:
Channels, books and projects that no coworker may read or act on for anyone, because Foo's AI policy excludes them from AI processing.
_Avoid_: Blocklist, deny-list

**Effective access**:
What a single tool call may touch: coworker scope ∩ requester's access ∩ audience.

### Execution

**Run**:
One piece of work by a coworker, started by a post, a schedule or an external event.
_Avoid_: Session, job, conversation

**Schedule**:
A standing instruction that makes a coworker run at set times with no requester, posting to its home channel.
_Avoid_: Cron job, recurring task

**Coworker config**:
The versioned record that defines a coworker: instruction layers, scope, limits, knowledge pointers, answer rules, approval policy, schedules and guardrail settings.
_Avoid_: Prompt, persona, settings

**Guardrail**:
A check on content at a named stage of a run that allows, flags, redacts, asks for a correction, or blocks. It never decides access.
_Avoid_: Filter, safety layer

**Reply envelope**:
The structured answer a coworker's model returns (answer, cited sources, named entities), from which the platform renders the chat message.

**Run token**:
A short-lived credential for one run that states the requester, the coworker, the scope and the audience.

**Identity map**:
The record linking each person to their account in every system.
