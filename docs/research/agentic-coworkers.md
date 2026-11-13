# Research: what "agentic coworkers" means for Foo

Researched 2026-11-13 against vendor docs, source repos and the local seed data. Anything not stated by a source is marked **[inference]**.

## TL;DR

- **Interpretation [inference]:** an "agentic coworker" is an **LLM agent that a team configures and that lives in Mattermost like a colleague**. It has its own bot account, sits in the team's channels, is @-mentioned or DM'd, and reacts to events or schedules. It works through tools that act in Gitea, BookStack and Redmine within scoped permissions, and it is auditable. In Anthropic's terms it is an *agent*, which means the model chooses its own tool use, and not a fixed *workflow*. In OpenAI's terms it is an LLM with instructions and tools, wrapped with guardrails, sessions and human-in-the-loop.
- **"Any and all teams can set up" is the core requirement.** It calls for self-service creation and per-team configuration (persona, instructions, which tools, which channels, which credentials), plus multi-tenant isolation across ~300 team channels. A single admin-configured chatbot does not meet it.
- **Mattermost's own Agents plugin does not solve this on this stack.** Mattermost 11.5 ships Agents plugin **v1.x**. In v1.x, agents are created only by admins in the System Console, tool calling is limited to DMs, and multiple agents and MCP need a license. The seed DB has **no license**, so the server runs with free-tier features. Self-service agent creation (`manage_own_agent`), channel tool calling, approval policies and auto-reply arrived in v2.x, which needs Mattermost ≥ 11.7, and the newest v2 releases need ≥ 12.0. Building our own service or plugin is therefore justified, and the Agents plugin is useful prior art.
- **In the seed data, "teams" are mostly channels, not Mattermost teams.** There are 2 MM teams (`foo`, `labs`) and 322 channels such as `Team Eng Identity`, plus private ones such as `Payroll` and `Team Exec Office Ceo`. The slugs match Gitea org teams (`team-eng-identity`, 42 teams, 40 repos in org `foo`). Redmine has 8 department projects and 652 issues. **[inference]** A "team" maps to channel ↔ Gitea team ↔ Redmine project ↔ BookStack book/shelf.

## 1. Definitions

| Source | What it says |
|---|---|
| Anthropic, *Building effective agents* (Dec 2024) | The umbrella term is "agentic systems". **Workflows** are "LLMs and tools are orchestrated through predefined code paths". **Agents** are "LLMs dynamically direct their own processes and tool usage". It advises the simplest solution that works, says agents suit open-ended tasks with unpredictable steps, recommends human checkpoints, stopping conditions such as max iterations and sandboxed testing, and says to invest in the agent-computer interface (ACI), meaning the quality of tool docs. |
| OpenAI Agents SDK docs | An agent is "LLMs equipped with instructions and tools". The primitives are handoffs/agents-as-tools and guardrails (input and output validation), plus tracing, sessions ("persistent memory layer") and human-in-the-loop. |
| Mattermost Agents plugin | Agents are bot users, each with its own instructions, model, tool access and access controls. Users reach them by DM, @mention in a channel (the reply goes in a thread) or the Agents RHS pane. Governance covers per-tool approval, user/team/channel access, audit logging and token usage tracking. |

**What makes it a coworker rather than a chatbot [inference, synthesised from the above]:**

1. **Persistent identity.** It has its own account, name and avatar, as a Mattermost bot does.
2. **Membership.** It is invited to channels and teams like a person.
3. **Agency.** It takes multi-step actions with tools in other systems.
4. **Asynchronous and proactive.** Events and schedules trigger it, not only chat turns.
5. **Scoped permissions.** It can do only what its team allows.
6. **Memory.** It keeps team knowledge and the context of ongoing tasks.
7. **Accountability.** It has an owner, an audit trail, approvals for risky actions, and is deactivated when its owner leaves. Mattermost already disables bots whose owner is deactivated.

## 2. Mattermost 11.5 integration surfaces

| Surface | Key facts | Source |
|---|---|---|
| **Bot accounts** | Only system admins or **plugins** can create bots. Admins must turn on `Enable Bot Account Creation` before bots can be created through the UI or API. Bots can't log in, have an owner, and are disabled when the owner is deactivated (`DisableBotsWhenOwnerIsDeactivated`). They are added to teams and channels like users and don't count toward licensed seats. They need a personal access token for the REST API. | docs.mattermost.com bot-accounts |
| **Personal access tokens** | Off by default. Only admins can create them unless an admin grants the role. A token carries the account's full permissions and does not expire. | docs.mattermost.com personal-access-token |
| **Plugins (server + webapp)** | The server side runs over RPC with hooks such as `MessageHasBeenPosted`, `MessageWillBePosted`, `UserHasJoinedChannel`, `ExecuteCommand`, `ServeHTTP` and `OnWebSocketConnect`. The API includes `EnsureBotUser`/`CreateBot`, `CreatePost`, `RegisterCommand`, the KV store and cluster events. The webapp side can add channel-header buttons, RHS panels and custom post types. **[inference]** Hook names come from the Go package index and should be checked against the 11.5 source. | developers docs; pkg.go.dev `server/public/plugin` |
| **Outgoing webhooks** | Fire on trigger words in **public channels only**. The callback replies with JSON. | docs: webhooks/outgoing |
| **Incoming webhooks** | Post into a channel from outside. They can't be migrated to bots and still belong to a user account. | bot-accounts doc |
| **Slash commands** | Team-scoped. The payload includes `user_id`, `channel_id` and `response_url`. Ephemeral or `in_channel` responses are supported. Work longer than ~3 s should use `response_url`, which allows up to 5 messages within 30 minutes. | docs: slash-commands/custom |
| **WebSocket API** | `/api/v4/websocket`. Authenticate by header or with an `authentication_challenge` that carries a token. Events include `posted`, `post_edited` and `reaction_added`. An external bot service can listen this way without being a plugin. | API reference introduction |
| **Interactive messages and dialogs** | Buttons and menus on posts, and modal dialogs opened with a `trigger_id`. They suit approve/reject human-in-the-loop steps. | developers docs: interactive-messages / interactive-dialogs |

**Mattermost Agents plugin: version matters.**

- **v1.x, the version shipped with 11.5.**
  - Agents are configured as a `config.bots` array in **System Console > Plugins > Agents** by admins only. Per-bot settings are Service, Model, Custom Instructions, Enable Vision/Tools and Access Control (teams, channels, users).
  - Tool calling is "limited to direct messages".
  - Remote MCP servers are configured globally, with one connection per user.
  - Multiple agents, fine-grained access control and MCP need an Entry, Enterprise or Enterprise Advanced license. The seed `licenses` table is empty, so none of these are available.
  - 11.5.7 bundles v1.14.2. The 11.5.0 bundled version was not found in the changelog excerpt read.
  - 11.5.0 notes that available agents now appear in @-mention autocomplete regardless of channel membership.
- **v2.x, which needs Mattermost ≥ 11.7.**
  - Agents are stored in the DB table `Agents_UserAgents` and managed on an Agents page. New permissions `manage_own_agent` and `manage_others_agent` let users create their own agents.
  - Each agent has tabs for Configuration, Access (channel access, user access, agent admins) and MCPs. Settings include max tool turns (30 by default).
  - Tool approval policies, write-capable built-in tools and remote MCP servers need Enterprise. Channel auto-reply and ABAC need Enterprise Advanced.
  - Only the requester can accept or reject a pending tool call. Mattermost tools run with the **requesting user's** permissions. External MCP tools run with per-user OAuth, or with a shared "service account", which only admins can enable.
  - Channel tool calling is an experimental setting (`Enable Channel Mention Tool Calling`).
  - The latest v2.9–2.12 releases need Mattermost ≥ 12.0.0.

**[inference]** The v2 design, with per-agent instructions, model, tool allow-list, channel and user access, agent admins, and approval and audit, is a good reference model to copy. It cannot be enabled on 11.5 without a license and an upgrade, and the goal is to *build* the system.

## 3. Tool APIs the agent acts through

| System | Auth | Identity delegation | Events | MCP |
|---|---|---|---|---|
| **Gitea 1.24** | Header `Authorization: token <t>`, Basic auth or OAuth2 bearer. Token scopes are `read:` or `write:` on `repository`, `issue`, `organization`, `user`, `admin` and others. | Admins can impersonate with the `Sudo:` header or `?sudo=<user>`. | Webhooks at repo, org, user and system level for push, issues, issue_comment, pull_request(+review) and workflow_* events, signed HMAC-SHA256 in `X-Gitea-Signature`. The compose file sets `ALLOWED_HOST_LIST: "*"`. | **First-party** `gitea/gitea-mcp`: stdio or HTTP, token from `GITEA_ACCESS_TOKEN` or a per-request `Authorization` header, OAuth 2.1, and a read-only mode. |
| **BookStack v26.09** | `Authorization: Token <id>:<secret>`. The user needs the role permission "Access System API". | No impersonation header was found. Content access "is limited by the roles & permissions assigned to the user", so each token sees only what its user can see. | Settings → Webhooks sends Slack-compatible POSTs on events. | No first-party server. Third-party ones exist (e.g. pnocera/bookstack-mcp-server). |
| **Redmine 6.0** | An admin must turn on "Enable REST API". Auth is the `X-Redmine-API-Key` header, `key=` or Basic auth. | **`X-Redmine-Switch-User: <login>`** when calling with an admin key (412 if the user is invalid). | **No native webhooks in 6.0.** Feature #29664 landed for **7.0**, so 6.0 needs polling with `updated_on` filters. Max 100 items per page. | None first-party found. |

Rate limits: BookStack defaults to 180 requests/min per user. The compose file raises it to 100000.

## 4. Design dimensions and open questions for the first version

1. **Tenancy model.** What is a "team": a channel, a Gitea team, a Redmine project? Who can create a coworker for it (channel admins, any member)? **[inference]** Key config by Mattermost channel or team and map it to resources in the other tools.
2. **Self-service setup UX.** A slash command (`/coworker create`) or interactive dialog works without a plugin. A plugin webapp gives a richer UI. Config fields would be persona, instructions, triggers, tool allow-list and approval rules.
3. **Identity and permissions. This is the biggest decision.**
   - **(a) Act as the bot**, with a scoped service token per tool. This is simple, but it creates a confused-deputy risk: a user can make the bot read things the user can't, such as the private `Payroll` channel or restricted BookStack pages.
   - **(b) Act on behalf of the requesting user**, through Gitea `Sudo`, Redmine `X-Redmine-Switch-User` or per-user tokens/OAuth. This keeps per-user ACLs but needs admin credentials or user consent. BookStack has no impersonation.
   - Agents v2 does a hybrid: user permissions for Mattermost tools, and a choice of OAuth or service account for external tools.
   - **[inference]** Also intersect the request with the coworker's configured scope and the channel's audience, so results posted in a channel don't leak to its members.
4. **Triggers.** @mention/DM through WebSocket or the `MessageHasBeenPosted` hook. Events through Gitea and BookStack webhooks, plus Redmine polling. Schedules such as stand-up or triage digests. Ignore bot-authored posts to avoid loops; Agents v2 needs the `activate_ai` opt-in for this.
5. **Human in the loop.** Reads run freely. Writes such as creating an issue, commenting on a PR or editing a page get approved through interactive buttons by the requester or a team role. Anthropic also recommends max-iteration and stop conditions.
6. **Memory and context.** Thread context, plus per-team notes in the KV store or DB. Retrieval from BookStack and Redmine instead of a vector DB is likely enough for a one-day build **[inference]**.
7. **Audit and accountability.** Log every tool call with who asked, what ran, under which identity and the result. Each coworker needs an owner and gets disabled when the owner leaves (Mattermost behaviour). Agent-authored posts should be labelled.
8. **Cost and rate limits.** Per-team token budgets and concurrency caps, a max tool-turn count, and a queue so ~300 teams don't starve each other.
9. **Prompt injection.** Chat messages, issue bodies, wiki pages and PR diffs are all untrusted input. Mitigations: tool allow-lists, write approvals, least-privilege tokens, never letting tool output widen scope, and treating cross-channel data carefully. Agents v1 kept tools to DMs, which Mattermost presents as a safety measure **[inference]**.
10. **Deployment shape.** Option A is an external agent service using a bot token, the WebSocket and the REST APIs. Option B is a Mattermost plugin with hooks, the KV store and a webapp UI. A hybrid is a thin plugin plus an external worker. Licensing on this server rules out the Enterprise ABAC/MCP features.

**Open questions to record as assumptions:** which LLM provider to use, given offline stack constraints; whether the agent may use admin credentials for impersonation; whether private channels are in scope; whether a coworker serves one channel or several.

## Sources

- Anthropic, Building effective agents: https://www.anthropic.com/engineering/building-effective-agents
- OpenAI Agents SDK: https://openai.github.io/openai-agents-python/
- Mattermost Agents plugin repo: https://github.com/mattermost/mattermost-plugin-agents (plugin.json `min_server_version` 12.0.0 on master; 6.2.1 at v1.14.2: https://raw.githubusercontent.com/mattermost/mattermost-plugin-agents/v1.14.2/plugin.json)
- Releases and minimum server versions: https://github.com/mattermost/mattermost-plugin-agents/releases
- Agents v2 admin guide: https://docs.mattermost.com/agents/docs/admin_guide.html
- Agents v1.14.2 admin guide: https://github.com/mattermost/mattermost-plugin-agents/blob/v1.14.2/docs/admin_guide.md
- Upgrading to 2.0: https://github.com/mattermost/mattermost-plugin-agents/blob/master/docs/upgrading_to_2.0.md
- Agents user guide: https://docs.mattermost.com/agents/docs/user_guide.html
- Mattermost v11 changelog (11.5, 11.7 Agents versions and permissions): https://docs.mattermost.com/product-overview/mattermost-v11-changelog.html
- Bot accounts: https://docs.mattermost.com/developers/integrate/reference/bot-accounts
- Personal access tokens: https://docs.mattermost.com/developers/integrate/reference/personal-access-token
- Plugins overview: https://docs.mattermost.com/developers/integrate/plugins/
- Plugin Go API: https://pkg.go.dev/github.com/mattermost/mattermost/server/public/plugin
- Outgoing webhooks: https://docs.mattermost.com/developers/integrate/webhooks/outgoing/
- Slash commands: https://docs.mattermost.com/developers/integrate/slash-commands/custom
- WebSocket (API reference intro): https://github.com/mattermost/mattermost/blob/master/api/v4/source/introduction.yaml
- Gitea API usage: https://docs.gitea.com/development/api-usage
- Gitea webhooks: https://docs.gitea.com/usage/webhooks
- Gitea MCP (official): https://gitea.com/gitea/gitea-mcp
- BookStack API docs (served by every instance at `/api/docs`): https://demo.bookstackapp.com/api/docs
- BookStack webhooks: https://www.bookstackapp.com/docs/admin/email-webhooks/
- Redmine REST API: https://www.redmine.org/projects/redmine/wiki/Rest_api
- Redmine webhooks feature (target 7.0): https://www.redmine.org/issues/29664
- Local seed: `seed/mattermost.sql.gz` (3023 users, 322 channels, 2 teams, empty `licenses`, only Playbooks and Calls bots), `seed/gitea.sql.gz` (org `foo`, 40 repos, 42 teams), `seed/redmine.sql.gz` (8 projects, 652 issues, 0 wiki pages).
