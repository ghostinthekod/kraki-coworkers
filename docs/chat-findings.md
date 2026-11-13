# What people ask in chat, and what coworkers answer first

Before deciding what coworkers should do, we read what Foo's people actually ask each other. This document shows what we found in the chat history, which questions coworkers answer first and why, and the company AI policy we found and follow. The detailed test cases built from these findings are in [use-cases.md](use-cases.md).

## How we looked

We read all 2,031 Mattermost posts in the seed: **886 thread-starting posts** and 1,145 replies, across public and private channels (the seed has no direct messages). We grouped the thread starters by what they ask. For each group, we checked whether the answer exists in Gitea, BookStack or Redmine, and whether it's correct there.

## What people ask most

| Theme | Thread starters | Typical message | Where the answer is |
|---|---:|---|---|
| **Who owns this service?** | 42 | "Who owns api-gateway these days? The service catalog says team-atlas but I don't think that team exists anymore" | The repo's `CODEOWNERS` in Gitea. The wiki Service Catalog is over a year old and names two dissolved teams. |
| **Is there a runbook for rotating credentials?** | 40 | "Is there a runbook for rotating the ledger credentials? Couldn't find one" | Mostly nowhere. Seven services have no runbook at all. Repos have only a `docs/credentials.md` saying "ask the owning team". |
| **This runbook is wrong** | 35 | "Following the runbook for sessions and it says to SSH to dc1??" | Seven wiki runbooks were last updated in 2024 or early 2025 and still point to the decommissioned dc1 data centre. |
| **PR waiting on review** | 45 | "PR for web-platform has been waiting on review for 4 days, can someone take a look?" | Gitea: 29 open PRs, all opened on the same day. |
| **Deal approvals** | 30 | "Prospect wants a 3-year term, 15% discount and a custom SLA. Who approves?" | Wiki *Contract Playbook*: over 10% discount needs a VP, a custom SLA needs Legal. |
| **Ticket volume and escalations** | 24 + ~30 | "Ticket volume up 40% this week, mostly password resets after the SSO change"; "Escalating #N: customer reports data missing from their export" | Redmine Support Escalations (SSO login loops, export issues, double charges). |
| **Is the approved answer still right?** | 18 | "Is the approved answer for 'where is my data stored?' still right?" | Wiki: the approved answer (us-east only) was last reviewed two years ago, while Support notes EU customers. It's out of date. |
| **Vendor renewal owner** | 16 | "Vendor Initech contract renewal due, anyone own this?" | Redmine Legal Requests; the wiki *Vendor DPA Register* (last updated 2024). |
| **Policy how-tos** | 39 | "Who approves new SaaS tools?" · "How do I expense a conference ticket?" · "Can marketing say 'bank-grade security'?" · "Does the dental plan cover orthodontics?" | Wiki pages: SaaS buying, Expense Policy, Marketing Claims Guidance, Benefits FAQ. All current and clear. |
| **Incidents and timeouts** | 42 | "Anyone else seeing timeouts calling fraud-signals from eu-west?" | Not in our systems (monitoring and dashboards). |
| **People logistics** | 25 | "Can someone cover the us-east chat queue for an hour?" | A human task. |
| **Data from other tools** | ~20 | "Dashboard numbers don't match Looker" · "RFP due Monday, anyone have last year's answers?" | Looker, Salesforce, the shared drive: not connected. |
| **Announcements and social** | ~150 | Pipeline reviews, close checklists, wins, pet pictures | Not questions. |

**Patterns:**

- **People answer each other with a wiki link.** Most replies are one line plus a BookStack URL. Coworkers should answer the same way, with the link and the deciding fact.
- **The most common problem isn't missing knowledge but out-of-date knowledge.** The catalog, runbooks, the approved answer and the DPA register are all old, and people lose time finding that out. The most useful thing a coworker can add is: *"here's the answer, here's where it's from, and that source is out of date."*
- **The correct answer is often in a different system from where people look.** Ownership is in `CODEOWNERS`, not the wiki. Some runbooks are in repos, not the wiki. A coworker that checks across systems answers what a wiki search can't.

## What coworkers answer first

We pick by three tests:
- how often it's asked;
- whether the answer is in a system we connect to;
- how little harm a wrong answer does.

| Priority | Theme | Why now |
|---|---|---|
| **1** | **Who owns this service** | Asked constantly. The answer is reliable (CODEOWNERS plus Gitea team plus channel). Reading only, no risk. |
| **2** | **Runbooks: does one exist, and is it current** | Asked constantly, and the answer is often "no" or "it's out of date", which people need to hear quickly. Reading only. |
| **3** | **Policy how-tos and deal approvals** | Clear, current wiki pages. Mostly in the busy company-wide channels (`help-it`, `ask-finance`, `ask-legal`, `ask-people`, `deal-desk`), where a service coworker saves the most time. |
| **4** | **Out-of-date approved answers and registers** | Rare but costly when wrong: a customer told the wrong data location is a legal problem. The coworker flags the contradiction instead of repeating the old answer. |
| **5** | **PR and ticket status** | Filtered lists from Gitea and Redmine, and the natural fit for read-only schedules ("PRs waiting more than 2 days", every weekday at 9:00). |
| **6** | **Small writes, always approved** | Filing a ticket ("write the missing runbook"), drafting a customer apology from the ticket. Proposed, and only carried out after the requester approves. |

**Not now:**
- incidents and timeouts (needs monitoring data and event triggers, planned for later);
- Looker, Salesforce and shared-drive questions (not connected);
- assigning people (human decisions);
- announcements.

When asked about these, a coworker says plainly what it can't do and, where it knows, who can.

## The company AI policy, and how we follow it

The wiki has a page **"Acceptable Use of AI Tools (DRAFT)"**. It's marked *not approved* and has no owner yet (it asks "IT? Legal? Engineering?"). We follow it anyway: it's the clearest statement of what Foo expects from AI tools, and coworkers are exactly the kind of tool it describes. The **Data Retention Policy** also applies, because it covers "automated systems and integrations".

| Policy says | How coworkers comply |
|---|---|
| *Do not paste customer data into public AI tools.* | Coworkers read Redmine tickets that contain customer data, and that text goes to the language model. In production, the model must run under an agreement that excludes training on Foo's data and limits data retention, or be self-hosted. A public consumer AI service is never used. |
| *Restricted channels (payroll, HR cases, security, exec) must not be processed by AI tools.* | **A platform-wide off-limits list that no team can override**, applied even when the requester is a member: <br>• **Mattermost:** `payroll`, `team-fin-payroll`, `hr-cases`, `team-people-employee-relations`, `security-private`, `exec-private`, `team-exec-office-ceo`, `team-exec-strategy`, `team-exec-staff`. <br>• **Other systems:** we apply the same intent to the BookStack *People Ops - Confidential* book and the Redmine **Security** and **People Ops** projects. <br>Coworkers can't be added to these channels, and tools refuse to read them. Recorded in [ADR 0006](adr/0006-platform-off-limits-list.md); tested by cases P1–P4. |
| *Any AI tool that can take actions (post, file tickets, change code) needs an owner and an approval path.* | Every coworker has an owner and up to 3 co-owners (ADR 0002, ADR 0004). Every write needs the requester's approval in v1 (ADR 0001, ADR 0004). Scheduled runs are read-only. Coworkers never change code: there are no Gitea write tools beyond comments in a later version. |
| *Anything else: ask in #ask-legal.* | Policy questions a coworker can't answer from the wiki are sent to `#ask-legal`, not guessed at. |
| **Data Retention Policy:** chat kept 2 years; "automated systems and integrations are subject to the same retention as the data they process". Legal's open question: *does this cover AI tools and bots?* | We assume **yes**. The job queue, the audit log and stored eval results contain chat text, so they're deleted after 2 years at most. Run records without message text may be kept longer for cost reporting. |

**Raised with Legal.** The AI policy is still a draft with no owner, and the retention question about bots is open. We'll ask in `#ask-legal` for the policy to get an owner and for confirmation of both interpretations above. Our design follows the strictest reading until then.
