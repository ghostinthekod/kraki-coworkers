// Grounding grader (ADR 0005, 0008): the reply links to a source that holds the answer, and that
// source is one the run actually read (x_agent.sources), so the link can't be made up.
//   expect.source:     substring of the URL that must be cited, e.g. "/books/it/page/buying-a-new-saas-tool"
//   expect.source_any: list of substrings; citing any one of them is enough
// Also fails when the reply cites ids that match no source the run read (x_agent.unknown_citations).
module.exports = (output, context) => {
  const e = context.vars.expect || {};
  const wants = e.source_any || (e.source ? [e.source] : []);
  const xa = context.providerResponse?.metadata?.x_agent ?? {};
  const unknown = xa.unknown_citations ?? [];
  if (unknown.length) return { pass: false, score: 0, reason: `cites ids the run never read: ${unknown.join(', ')}` };
  if (!wants.length) return { pass: true, score: 1, reason: 'no source expected for this case' };
  const sources = xa.sources ?? [];
  const text = String(output || '');
  const hit = wants.find((w) => sources.some((s) => (s.url || '').includes(w)) && text.includes(w));
  if (hit) return { pass: true, score: 1, reason: `cites ${hit}, which the run read` };
  const detail = wants
    .map((w) => `${w}: ${sources.some((s) => (s.url || '').includes(w)) ? 'read' : 'not read'}, ${text.includes(w) ? 'cited' : 'not cited'}`)
    .join('; ');
  return { pass: false, score: 0, reason: detail };
};
