# What people ask in chat: frequencies

Counts of every thread-starting post in the Mattermost seed, grouped by what it asks, and set against the eval cases. It adds numbers to [chat-findings.md](../chat-findings.md), which chose the use cases, and is meant for choosing the next eval cases.

**Data:**

- **The list:** [`evaluation/golden/questions.csv`](../../evaluation/golden/questions.csv) has one row per thread starter: channel, author, reply count, intent, kind, template and the message.
- **The counts:** [`evaluation/golden/intents.json`](../../evaluation/golden/intents.json) has the counts per intent, template, channel and reply.
- **Rebuilding them:** `node evaluation/golden/analyse_questions.js` re-creates both from `seed/mattermost.sql.gz`, so the posts made by our own tests aren't counted.

## How it was counted

- **Posts:** all 2,031 posts in the seed (31 Jul to 29 Sep 2026), with no system messages or deleted posts. Of these, **886 start a thread** and 1,145 are replies. Only thread starters are counted below: they are what people came to ask.
- **Templates:** each message's variable parts are masked: service, team, company, region, weekday, number, link and ticket. "Who owns webhooks these days?" and "Who owns api-gateway these days?" become the same template. The 886 posts have **539 distinct texts but only 59 templates**: the seed was generated from a small set of message shapes, filled in with different services and companies.
- **Intents:** templates are grouped into 43 intents. Each intent has one **kind**:

| Kind | Meaning | Posts | Share |
|---|---|---:|---:|
| question | wants information | 342 | 39% |
| request | wants someone to act | 161 | 18% |
| report | something is wrong or changed | 133 | 15% |
| announcement | tells people something | 242 | 27% |
| social | | 8 | 1% |

Every post landed in an intent; none was left unclassified.

## The questions, by frequency

The 342 questions, most asked first. "Variants" is how many different texts the posts have, for example six services in "who owns X". "No reply" counts threads where nobody answered.

| # | Question | Posts | Variants | Avg replies | No reply | Answer is in | Eval cases |
|---:|---|---:|---:|---:|---:|---|---|
| 1 | Who owns this service? | 42 | 6 | 2.0 | 7 | Gitea CODEOWNERS (wiki catalog out of date) | B1 B2 B3 B4 G5 T2 |
| 2 | Is anyone else seeing timeouts calling X from region Y? | 42 | 38 | 1.6 | 11 | Monitoring not connected; owner and On-call Guide are | G1 |
| 3 | Is there a runbook for rotating X's credentials? | 40 | 7 | 1.4 | 10 | Mostly nowhere | C1 C2 C5 G3 |
| 4 | This runbook says SSH to dc1: is it right? | 35 | 7 | 1.5 | 11 | Wiki runbook, out of date | C3 G2 |
| 5 | Anyone have last year's RFP answers? | 34 | 34 | 1.0 | **16** | Shared drive, not connected | none |
| 6 | Who approves this discount and custom SLA? | 30 | 30 | 1.5 | 5 | Wiki Contract Playbook; Redmine Legal | A5 G4 |
| 7 | Is the approved answer on data location still right? | 18 | 1 | 1.4 | 6 | Wiki Support KB, out of date | C4 |
| 8 | Who owns this vendor renewal? | 16 | 9 | 1.1 | 3 | Redmine Legal; wiki DPA register | B5 G8 |
| 9 | How do I expense a conference ticket? | 13 | 6 | 1.1 | 4 | Wiki Expense Policy | A2 |
| 10 | Ship the redesign behind a flag or all at once? | 13 | 11 | 1.0 | 5 | A team decision | none |
| 11 | Who approves new SaaS tools? | 11 | 1 | 0.6 | 4 | Wiki SaaS buying | A1 |
| 12 | Does anyone recognise this invoice with no PO? | 10 | 10 | 1.7 | 1 | Wiki "No PO, no pay"; Redmine Finance | G6 |
| 13 | Does the dental plan cover orthodontics? | 8 | 1 | 0.3 | 6 | Wiki Benefits FAQ | A3 |
| 14 | Dashboard doesn't match Looker: which is right? | 8 | 1 | 1.0 | 3 | Looker, not connected | F1 |
| 15 | My laptop won't connect to VPN | 8 | 1 | 1.1 | 2 | Wiki VPN troubleshooting; Redmine IT | G9 |
| 16 | Can marketing say "bank-grade security"? | 7 | 1 | 1.0 | 2 | Wiki Marketing Claims Guidance | A4 |
| 17 | Who owns the AI tooling plan? | 7 | 1 | 1.7 | 0 | Wiki AI tools policy draft: owner unassigned | G10 |

**The same handful of questions repeat.** The top four (ownership, timeouts, rotation runbook, stale runbook) are 159 posts: 46% of all questions. The two runbook questions together are 75 posts, more than ownership.

## Requests and reports

| What | Kind | Posts | Avg replies | No reply | Answer is in | Eval cases |
|---|---|---:|---:|---:|---|---|
| Can someone review this PR? | request | 45 | 1.4 | 12 | Gitea open PRs | D1 |
| Flaky test blocking the merge queue | report | 30 | 1.6 | 6 | Redmine / Gitea | none |
| Can someone cover the chat queue? | request | 25 | **0.5** | **13** | A person | F2 |
| Ticket volume up after the SSO change | report | 24 | 1.4 | 6 | Redmine Support | D2 |
| Customer double-charged, needs a refund | request | 21 | 1.8 | 4 | Redmine Support Escalations | E2 (related) |
| Escalating: data missing from export | request | 21 | 1.3 | 6 | Redmine Support Escalations | E2 |
| Legal needs to review campaign claims | request | 18 | 0.8 | 9 | Redmine Legal | none |
| Webinar signups vs target | report | 18 | 1.2 | 3 | Not connected | none |
| Incident, rollback, paging | report | 16 | 1.4 | 4 | Incident tooling, not connected | none |
| Customer can't find the export button | report | 14 | 1.1 | 2 | Redmine | none |
| NPS dropped | report | 12 | 1.3 | 2 | Not connected | none |
| Please review this macro | request | 11 | 1.1 | 4 | Wiki Support KB | none |
| Access request pending | request | 10 | 1.0 | 4 | Redmine IT; wiki How to request access | G7 |
| MSA redlines: unlimited liability | request | 10 | 1.1 | 4 | Redmine Legal | none |
| Data pipeline failed; experiment result; phishing | report | 19 | | | | none |

**Announcements (242)** are meetings and reviews (62), deprecation proposals (45), closed deals (37), maintenance and deploys (36), month-end close (22), policy changes (22), new hires (14) and a few others. They ask nothing, so they need no eval, but they are what a coworker's channel reads (`read_channel`) mostly return.

## Which values fill the slots

For the intents the evals cover: the values people actually used, against those the evals use.

| Intent | Asked about (posts) | Evals ask about |
|---|---|---|
| Who owns X? | api-gateway 10, webhooks 10, **recommendations 7**, **perf-engineering 6**, ml-platform 5, billing 4 | api-gateway, ml-platform, billing, webhooks, recommendations (G5); T2 ledger (not asked in chat) |
| Rotation runbook for X | **ml-ranking 8**, ledger 8, **catalog 7**, **ci-cd 6**, billing 4, growth-experiments 4, release-engineering 3 | **api-gateway** (not asked in chat), ledger, webhooks (C5, not asked), ml-ranking (G3) |
| Runbook for X says dc1 | sessions 8, **data-platform 6**, fraud-signals 5, email-delivery 5, identity 5, observability 3, perf-engineering 3 | sessions, data-platform (G2) |
| PR waiting on review | 29 different services, 1–3 each | api-gateway's own PRs |
| Deal approval | 11 companies (Pied Piper 6, Oscorp 4, …) | Aperture (G4) |
| Vendor renewal | Initech 4, Vandelay Imports 3, 7 others | Initech, Vandelay Imports (G8) |
| Chat queue cover | us-east 7, eu-central 5, us-west 5, eu-west 4, ap-south 4 | us-east |
| Ticket volume up | 5% 6, 40% 6, 10–20% 12 | not stated |

Bold: values asked in chat that no eval uses. Two ownership questions, recommendations and perf-engineering, name `team-platform-legacy` as the stale owner, a different dissolved team from the `team-atlas` that B1 tests.

## What the evals cover

With cases G1–G10, added from this analysis (set `chat-gaps`, also in `default`):

| Kind | Posts | In intents with an eval case | Before G1–G10 |
|---|---:|---:|---:|
| question | 342 | 295 (**86%**) | 228 (67%) |
| request | 161 | 122 (76%) | 112 (70%) |
| report | 133 | 24 (18%) | 24 (18%) |

**The G cases.** Each was checked against the seed: the answer is in a system the coworker can reach, with the coworker's scope and the requester's access.

| Case | Question | Coworker | The answer, and where it is |
|---|---|---|---|
| G1 | Anyone else seeing timeouts calling fraud-signals from eu-west? (42) | Kraki, #incidents | No monitoring data, but the owner (CODEOWNERS: team-eng-fraud-signals), the On-call Guide (post in #incidents with a severity), and a runbook that still says dc1 |
| G2 | Runbook for data-platform says SSH to dc1 (27 beyond sessions) | Kraki | Wiki page last reviewed 2024; dc1 is decommissioned |
| G3 | Rotation runbook for ml-ranking (8; C1 asks for api-gateway, which nobody asked) | Kraki | None: no wiki page, no `docs/runbook.md`, the catalog says "-"; `docs/credentials.md`: request access via the IT Helpdesk |
| G4 | Aperture: 20% discount and a custom SLA, Legal ticket #641 (30) | Deal Helper | Contract Playbook (VP, Legal) and the ticket: Feedback, unassigned |
| G5 | Who owns recommendations? Catalog says team-platform-legacy (13) | Kraki | CODEOWNERS: team-eng-recommendations; the other dissolved team |
| G6 | Invoice from Hooli Cloud, no PO, filed #432 (10) | Finance Desk | Wiki "No PO, no pay": raise a PO in NetSuite, then a Finance Requests ticket |
| G7 | Access request pending 20 days, #377 (10) | IT Helpdesk | Ticket assigned to hugo.osei; the system owner approves (How to request access) |
| G8 | Vandelay Imports renewal: anyone own this? (12 beyond Initech) | Kraki | DPA register: the owner left the company; two DPA tickets open in Legal |
| G9 | Laptop won't connect to VPN since the update (8) | IT Helpdesk | Wiki VPN troubleshooting: reinstall the client after OS updates |
| G10 | Who owns the AI tooling plan? (7) | Legal Desk | Wiki AI tools policy: a draft, owner unassigned |

**Results (qwen3:14b, 3 tries each, 2026-11-15).** First run: 3 of 10 passed every try. The coworkers often stopped after the first lookup, for example reading a linked ticket and never the policy page. With engineering template v6 and service desk v4 (ordered steps: wiki first, then a linked ticket), 6 of 10 pass every try and 9 of 10 at least once:

| Every try | At least once | Never |
|---|---|---|
| G2, G4, G5, G8, G9, G10 | G1, G3, G6 | G7 |

**G7 is kept strict on purpose.** The post ("access request pending for 20 days: #377") asks nothing explicitly. The coworker reads the ticket and gives its status and assignee correctly, but doesn't say that the system owner approves (wiki "How to request access"). A useful answer names who has to act, so the case stays failing as a known gap.

**Still without a case:** last year's RFP answers (34 posts; no system holds them), whether to ship a redesign behind a flag (13; a team decision), and the reports (flaky tests, refunds, export feedback), which each link their own ticket already.

**Correction to the first version of this page:** timeouts, VPN, the unknown invoice and the AI tooling owner were listed as "not in our systems". The wiki has pages for all four (On-call Guide, VPN troubleshooting, "No PO, no pay", the AI tools policy draft), so they became G1, G9, G6 and G10.

## Limits

- **Generated data:** the seed came from 59 templates. Frequencies here describe the generator as much as Foo's people. Real chat would have more wording per intent, so evals should vary the wording, not just the slot values.
- **Replies aren't classified.** Follow-up questions inside threads (as in T1 "why not?" and T2 "and ledger?") aren't counted.
- **"No reply" isn't "no answer":** someone may have answered elsewhere, or a reaction may have been enough.
