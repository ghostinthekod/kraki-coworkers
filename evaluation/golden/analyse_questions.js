#!/usr/bin/env node
// What people ask in Foo's Mattermost: every thread-starting post in the seed, grouped into
// templates (the message with its variable parts masked) and intents, with counts.
//
//   node evaluation/golden/analyse_questions.js [seed/mattermost.sql.gz]
//
// Writes, next to this script:
//   questions.csv   one row per thread starter: intent, kind, template and the message
//   intents.json    the counts per intent (and per template), for the report and the eval viewer
// The report built from them is docs/research/question-frequency.md.

const fs = require('fs');
const path = require('path');
const zlib = require('zlib');

const here = __dirname;
const dump = process.argv[2] || path.join(here, '..', '..', 'seed', 'mattermost.sql.gz');

// ---- read the seed dump ------------------------------------------------------------------
const lines = zlib.gunzipSync(fs.readFileSync(dump)).toString('utf8').split('\n');
const unescape = (v) => (v === '\\N' ? null : v.replace(/\\(.)/g, (_, c) => ({ n: '\n', t: '\t', r: '\r', '\\': '\\' })[c] ?? c));
function table(name) {
  const start = lines.findIndex((l) => l.startsWith(`COPY public.${name} (`));
  const cols = lines[start].match(/\((.*)\) FROM stdin/)[1].split(', ').map((c) => c.replace(/"/g, ''));
  const rows = [];
  for (let i = start + 1; lines[i] !== '\\.'; i++) {
    const vals = lines[i].split('\t').map(unescape);
    rows.push(Object.fromEntries(cols.map((c, j) => [c, vals[j]])));
  }
  return rows;
}
const users = Object.fromEntries(table('users').map((u) => [u.id, u.username]));
const channels = Object.fromEntries(table('channels').map((c) => [c.id, c]));
const all = table('posts').filter((p) => p.deleteat === '0' && !p.type);
const replies = {};
for (const p of all) if (p.rootid) replies[p.rootid] = (replies[p.rootid] || 0) + 1;
const starters = all.filter((p) => !p.rootid);

// ---- templates: the message with its variable parts masked --------------------------------
const grab = (re) => new Set(starters.flatMap((p) => [...p.message.matchAll(re)].map((m) => m[1].toLowerCase().trim())));
const services = new Set([
  ...grab(/who owns ([a-z0-9-]+) these days/gi),
  ...grab(/rotating the ([a-z0-9-]+) credentials/gi),
  ...grab(/runbook for ([a-z0-9-]+) and it says/gi),
  ...grab(/PR for ([a-z0-9-]+) has been/gi),
  ...grab(/timeouts calling ([a-z0-9-]+) from/gi),
  ...grab(/endpoints of ([a-z0-9-]+) by/gi),
  ...grab(/heads up: ([a-z0-9-]+) will have/gi),
  ...grab(/flaky test in ([a-z0-9-]+) is/gi),
  ...grab(/should the ([a-z0-9-]+) redesign/gi),
  ...grab(/experiment on ([a-z0-9-]+) reached/gi),
  ...grab(/access request to the ([a-z0-9-]+) admin/gi),
]);
const companies = new Set([
  ...grab(/closed ([^!]+)!/gi),
  ...grab(/prospect ([a-z][\w ]+?) wants/gi),
  ...grab(/vendor ([a-z][\w ]+?) contract/gi),
  ...grab(/rfp from ([a-z][\w ]+?) due/gi),
  ...grab(/customer ([a-z][\w ]+?) double-charged/gi),
  ...grab(/enterprise customer ([a-z][\w ]+?) reports/gi),
  ...grab(/customer feedback: ([a-z][\w ]+?) can't/gi),
  ...grab(/msa redlines from ([a-z][\w ]+?):/gi),
  ...grab(/invoice from ([a-z][\w ]+?) for/gi),
  ...grab(/data sharing with ([a-z][\w ]+?)$/gim),
]);
const esc = (s) => s.replace(/[.*+?^${}()|[\]\\-]/g, '\\$&');
function template(message) {
  let t = message.toLowerCase();
  t = t.replace(/\[#\d+\]\([^)]*\)/g, '<ticket>').replace(/#\d+/g, '<ticket>');
  t = t.replace(/https?:\/\/[^\s)]+?(?=[)\s]|\.(\s|$)|$)/g, '<link>');
  t = t.replace(/\bteam-[a-z0-9-]+/g, '<team>');
  for (const c of [...companies].sort((a, b) => b.length - a.length)) t = t.replace(new RegExp(`\\b${esc(c)}\\b`, 'g'), '<company>');
  for (const s of [...services].sort((a, b) => b.length - a.length)) t = t.replace(new RegExp(`(?<![a-z0-9-]|service )${esc(s)}(?![a-z0-9-])`, 'g'), '<service>');
  t = t.replace(/\b(us|eu|ap)-(east|west|central|south|north)(-\d)?\b/g, '<region>');
  t = t.replace(/\b(monday|tuesday|wednesday|thursday|friday)\b/g, '<day>');
  t = t.replace(/\$?\d[\d,.]*(%|k|m)?/g, '<n>');
  return t.replace(/\s+/g, ' ').trim();
}

// ---- intents -------------------------------------------------------------------------------
// kind: question (wants information) | request (wants someone to act) | report (something is
// wrong) | announcement | social. answer: where the answer lives, if anywhere. evals: the eval
// cases that ask it (evaluation/eval-harness/tests).
const INTENTS = [
  // questions a coworker can answer from Gitea, BookStack or Redmine
  ['ownership', 'Who owns this service?', 'question', 'Gitea CODEOWNERS (the wiki catalog is out of date)', ['B1', 'B2', 'B3', 'B4', 'G5', 'T2'], /^who owns <service> these days/],
  ['rotation-runbook', 'Is there a runbook for rotating credentials?', 'question', 'Mostly nowhere: Gitea docs/credentials.md, wiki runbooks', ['C1', 'C2', 'C5', 'G3'], /runbook for rotating/],
  ['stale-runbook', 'This runbook says dc1: is it right?', 'question', 'Wiki runbook (out of date)', ['C3', 'G2'], /following the runbook for .* ssh to dc/],
  ['approved-answer', "Is the approved answer still right?", 'question', 'Wiki Support KB (out of date)', ['C4'], /approved answer for/],
  ['deal-approval', 'Who approves this discount / SLA?', 'question', 'Wiki Contract Playbook; Redmine Legal', ['A5', 'G4'], /wants a <n>-year term/],
  ['vendor-renewal', 'Who owns this vendor renewal?', 'question', 'Redmine Legal Requests; wiki DPA register', ['B5', 'G8'], /vendor <company> contract renewal/],
  ['saas-approval', 'Who approves new SaaS tools?', 'question', 'Wiki SaaS buying', ['A1'], /who approves new saas/],
  ['expense', 'How do I expense a conference ticket?', 'question', 'Wiki Expense Policy', ['A2'], /expense a conference ticket/],
  ['benefits', 'Does the dental plan cover orthodontics?', 'question', 'Wiki Benefits FAQ', ['A3'], /dental plan/],
  ['marketing-claim', "Can marketing say 'bank-grade security'?", 'question', 'Wiki Marketing Claims Guidance', ['A4'], /bank-grade security/],
  ['unknown-invoice', 'Does anyone recognise this invoice?', 'question', 'Wiki "No PO, no pay"; Redmine Finance (the filed ticket)', ['G6'], /invoice from .* anyone recognize/],
  // questions our systems can't answer
  ['timeouts', 'Is anyone else seeing timeouts?', 'question', 'Monitoring not connected; owner (CODEOWNERS) and wiki On-call Guide', ['G1'], /seeing timeouts calling/],
  ['dashboard-mismatch', "Dashboard doesn't match Looker: which is right?", 'question', 'Looker (not connected)', ['F1'], /don't match looker/],
  ['rfp-answers', "Anyone have last year's RFP answers?", 'question', 'Shared drive (not connected)', [], /rfp from .* last year's answers/],
  ['ai-tooling-owner', 'Who owns the AI tooling plan?', 'question', 'Wiki AI tools policy draft: owner unassigned', ['G10'], /ai tooling across teams/],
  ['ship-decision', 'Ship the redesign behind a flag?', 'question', 'A team decision', [], /redesign ship behind a flag/],
  ['vpn', "My laptop won't connect to VPN", 'question', 'Wiki VPN troubleshooting; Redmine IT', ['G9'], /won't connect to vpn/],
  // requests for someone to act
  ['pr-review', 'Can someone review this PR?', 'request', 'Gitea open PRs', ['D1'], /waiting on review/],
  ['queue-cover', 'Can someone cover the chat queue?', 'request', 'A person', ['F2'], /cover the <region> chat queue/],
  ['macro-review', 'Please review this macro', 'request', 'Wiki Support KB', [], /new macro for/],
  ['claims-review', 'Legal needs to review the campaign claims', 'request', 'Redmine Legal', [], /legal needs to review the claims/],
  ['access-request', 'My access request is pending', 'request', 'Redmine IT; wiki How to request access', ['G7'], /access request to the/],
  ['refund', 'Customer double-charged, needs a refund', 'request', 'Redmine Support Escalations', ['E2'], /double-charged on renewal/],
  ['export-escalation', 'Escalating: customer data missing from export', 'request', 'Redmine Support Escalations', ['E2'], /reports data missing from their export/],
  ['msa-redlines', 'MSA redlines: unlimited liability', 'request', 'Redmine Legal', [], /msa redlines/],
  // reports: something is wrong or changed
  ['ticket-volume', 'Ticket volume up after the SSO change', 'report', 'Redmine Support', ['D2'], /ticket volume up/],
  ['flaky-test', 'Flaky test blocking the merge queue', 'report', 'Redmine / Gitea', [], /flaky test/],
  ['incident', 'Incident, rollback or paging', 'report', 'Incident tooling (not connected)', [], /^(sev<n>|rolling back|paging|elevated <n>xx)/],
  ['pipeline-failed', 'Data pipeline failed overnight', 'report', 'Redmine', [], /pipeline for <service> events failed/],
  ['nps', 'NPS dropped', 'report', 'Survey tool (not connected)', [], /nps dropped/],
  ['export-feedback', "Customer can't find the export button", 'report', 'Redmine', [], /can't find the export button/],
  ['phishing', 'Phishing campaign', 'report', 'Security', [], /phishing campaign/],
  ['webinar', 'Webinar signups vs target', 'report', 'Marketing tools (not connected)', [], /webinar signups/],
  ['experiment', 'Experiment reached significance', 'report', 'Experiment tooling (not connected)', [], /reached significance/],
  // announcements
  ['deprecation', 'Proposal: deprecate old endpoints', 'announcement', 'Gitea RFC', [], /proposal: deprecate/],
  ['maintenance', 'Maintenance window / deploy', 'announcement', '', [], /maintenance window|^deploying /],
  ['meetings', 'Meeting moved / please update before it', 'announcement', '', [], /pipeline review <day>|roadmap review moved|all-hands|board deck|performance review cycle/],
  ['finance-close', 'Month-end close checklist', 'announcement', 'Wiki Finance', [], /close checklist/],
  ['policy-change', 'Policy changed / reminder', 'announcement', 'Wiki Company Policies', [], /policy changed|data retention policy|travel policy|dpas must be signed/],
  ['hiring', 'New hires and joiners', 'announcement', '', [], /new hires starting|new joiners/],
  ['deal-won', 'Closed a deal', 'announcement', '', [], /^closed .*!/],
  ['other-announcement', 'Other notices', 'announcement', '', [], /off-cycle payroll|new case opened/],
  ['social', 'Social', 'social', '', [], /pet pictures|running club|lost: /],
];

function intentOf(t) {
  return INTENTS.find((i) => i[5].test(t)) || ['unclassified', 'Unclassified', 'unclassified', '', [], null];
}

// ---- rows ----------------------------------------------------------------------------------
const rows = starters.map((p) => {
  const t = template(p.message);
  const [id, , kind] = intentOf(t);
  const ch = channels[p.channelid] || {};
  return {
    post_id: p.id,
    posted: new Date(Number(p.createat)).toISOString().slice(0, 16).replace('T', ' '),
    channel: ch.name,
    private: ch.type === 'P',
    author: users[p.userid],
    replies: replies[p.id] || 0,
    intent: id,
    kind,
    template: t,
    message: p.message.replace(/\s+/g, ' ').trim(),
  };
});

const csv = (v) => (/[",\n]/.test(String(v)) ? `"${String(v).replace(/"/g, '""')}"` : String(v));
const header = ['post_id', 'posted', 'channel', 'private', 'author', 'replies', 'intent', 'kind', 'template', 'message'];
fs.writeFileSync(path.join(here, 'questions.csv'), [header.join(','), ...rows.map((r) => header.map((h) => csv(r[h])).join(','))].join('\n') + '\n');

// ---- counts --------------------------------------------------------------------------------
const intents = INTENTS.map(([id, label, kind, answer, evals]) => {
  const rs = rows.filter((r) => r.intent === id);
  const templates = {};
  for (const r of rs) templates[r.template] = (templates[r.template] || 0) + 1;
  return {
    id, label, kind, answer, evals,
    posts: rs.length,
    share: +(rs.length / rows.length * 100).toFixed(1),
    distinct_messages: new Set(rs.map((r) => r.message.toLowerCase())).size,
    templates: Object.entries(templates).sort((a, b) => b[1] - a[1]).map(([template, posts]) => ({ template, posts })),
    channels: Object.entries(rs.reduce((a, r) => ((a[r.channel] = (a[r.channel] || 0) + 1), a), {})).sort((a, b) => b[1] - a[1]).map(([channel, posts]) => ({ channel, posts })),
    authors: new Set(rs.map((r) => r.author)).size,
    replies_avg: rs.length ? +(rs.reduce((s, r) => s + r.replies, 0) / rs.length).toFixed(2) : 0,
    unanswered: rs.filter((r) => r.replies === 0).length,
  };
}).filter((i) => i.posts > 0).sort((a, b) => b.posts - a.posts);

const unclassified = rows.filter((r) => r.intent === 'unclassified');
const byKind = rows.reduce((a, r) => ((a[r.kind] = (a[r.kind] || 0) + 1), a), {});
const summary = {
  source: path.relative(path.join(here, '..', '..'), dump).replace(/\\/g, '/'),
  posts: all.length,
  thread_starters: rows.length,
  replies: all.length - rows.length,
  distinct_messages: new Set(rows.map((r) => r.message.toLowerCase())).size,
  templates: new Set(rows.map((r) => r.template)).size,
  from: rows.map((r) => r.posted).sort()[0],
  to: rows.map((r) => r.posted).sort().at(-1),
  by_kind: byKind,
  unclassified: unclassified.map((r) => r.message),
  intents,
};
fs.writeFileSync(path.join(here, 'intents.json'), JSON.stringify(summary, null, 1) + '\n');

console.log(`${rows.length} thread starters, ${summary.distinct_messages} distinct messages, ${summary.templates} templates, ${intents.length} intents`);
console.log('by kind', JSON.stringify(byKind));
console.log('unclassified', unclassified.length, unclassified.slice(0, 10).map((r) => r.template));
for (const i of intents) console.log(String(i.posts).padStart(3), `${i.share}%`.padStart(6), i.kind.padEnd(12), i.id.padEnd(20), `variants ${i.templates.length}`, `msgs ${i.distinct_messages}`, `replies ${i.replies_avg}`, `evals ${i.evals.join(' ') || '-'}`);
