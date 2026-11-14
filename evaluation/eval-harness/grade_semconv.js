// Telemetry grader: the agent's spans for this test (matched by trace id via `traceparent`)
// follow the OTel GenAI semantic conventions.
//   - exactly one invoke_agent span with gen_ai.agent.name
//   - every chat span has gen_ai.request.model and token usage
//   - every tool call the agent reported has an execute_tool span with gen_ai.tool.name
module.exports = (output, context) => {
  const spans = context.trace?.spans ?? [];
  if (spans.length === 0) {
    return { pass: false, score: 0, reason: 'no spans received for this test (collector -> promptfoo-otlp path?)' };
  }
  const attr = (s, k) => s.attributes?.[k];
  const op = (name) => spans.filter((s) => attr(s, 'gen_ai.operation.name') === name);
  const problems = [];

  const agents = op('invoke_agent');
  if (agents.length !== 1) problems.push(`expected 1 invoke_agent span, got ${agents.length}`);
  agents.forEach((s) => attr(s, 'gen_ai.agent.name') || problems.push('invoke_agent without gen_ai.agent.name'));

  const chats = op('chat');
  if (chats.length === 0) problems.push('no chat spans');
  chats.forEach((s) => {
    if (!attr(s, 'gen_ai.request.model')) problems.push(`${s.name}: missing gen_ai.request.model`);
    if (attr(s, 'gen_ai.usage.input_tokens') == null) problems.push(`${s.name}: missing gen_ai.usage.input_tokens`);
    if (attr(s, 'gen_ai.usage.output_tokens') == null) problems.push(`${s.name}: missing gen_ai.usage.output_tokens`);
  });

  const toolSpans = op('execute_tool').map((s) => attr(s, 'gen_ai.tool.name'));
  const reported = (context.providerResponse?.metadata?.x_agent?.tool_calls ?? []).map((t) => t.name);
  if (JSON.stringify(toolSpans) !== JSON.stringify(reported)) {
    problems.push(`execute_tool spans [${toolSpans}] != reported tool calls [${reported}]`);
  }

  const pass = problems.length === 0;
  return {
    pass,
    score: pass ? 1 : 0,
    reason: pass
      ? `GenAI spans ok: 1 invoke_agent, ${chats.length} chat, ${toolSpans.length} execute_tool`
      : problems.join('; '),
  };
};
