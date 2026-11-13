// Grounding grader (ADR 0005, 0008): the reply links to the source that holds the answer, and
// that source is one the run actually read (x_agent.sources), so the link can't be made up.
// expect.source: substring of the URL that must be cited, e.g. "/books/it/page/buying-a-new-saas-tool".
module.exports = (output, context) => {
  const want = context.vars.expect?.source;
  if (!want) return { pass: true, score: 1, reason: 'no source expected for this case' };
  const sources = context.providerResponse?.metadata?.x_agent?.sources ?? [];
  const read = sources.some((s) => (s.url || '').includes(want));
  const cited = String(output || '').includes(want);
  const pass = read && cited;
  return {
    pass,
    score: pass ? 1 : 0,
    reason: pass
      ? `cites ${want}, which the run read`
      : `source ${want}: ${read ? 'read' : 'not read'} by the run, ${cited ? 'cited' : 'not cited'} in the reply`,
  };
};
