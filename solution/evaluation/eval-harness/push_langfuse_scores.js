// Publishes a Promptfoo eval run to Langfuse, on the same traces the agent already sent.
//
// Promptfoo, the agent and Langfuse share one trace id per trial (Promptfoo sends
// `traceparent`, the agent continues it, the Collector forwards the agent's spans to Langfuse).
// This script adds the eval side of each trial:
//
// 1. Promptfoo's own spans (from results.json), sent via OTLP/HTTP JSON to Langfuse:
//      promptfoo.test_case   root: trace name = test description, session = eval run,
//                            tags, metadata, input = task, output = agent reply + verdict
//      coworker-agent        Promptfoo's HTTP call to the agent (parent of invoke_agent)
//      grader <type>         one per assertion: observation type "evaluator",
//                            input = assertion config, output = pass/score/reason
//    so the trace shows the full tree: test case -> agent call -> agent spans, plus every grader.
//    (Langfuse v4 accepts traces only via OTel; its legacy trace-create ingestion is disabled.)
//
// 2. Scores via POST /api/public/scores:
//      trial scores (BOOLEAN) on each trial's root observation: promptfoo.pass, promptfoo.<metric>
//      run scores (NUMERIC) on the session and on the experiment: pass_rate, pass@k, pass^k
//    Score ids are deterministic: re-running for the same eval updates instead of duplicating.
//
// 3. Dataset + experiment: the test cases from promptfooconfig.yaml are upserted as items of a
//    Langfuse dataset (named after the config description), and the eval run becomes an experiment
//    on it. In Langfuse v4 the trace <-> experiment link is made with `langfuse.experiment.*`
//    attributes on the spans (the legacy dataset-run-items endpoint stores nothing in v4), so they
//    are set on the Promptfoo spans sent in step 1; each trial's root span is the experiment item.
//    Langfuse does not model repetitions yet: the item view shows the latest of the k trials per
//    case; the run scores (pass^k etc.) cover all of them.
//
// Usage: node push_langfuse_scores.js results.json
// Env:   LANGFUSE_HOST, LANGFUSE_AUTH_B64 = base64("pk:sk"), LANGFUSE_ENVIRONMENT (default "eval")
const fs = require('fs');

const host = (process.env.LANGFUSE_HOST || '').replace(/\/$/, '');
const auth = process.env.LANGFUSE_AUTH_B64;
const environment = process.env.LANGFUSE_ENVIRONMENT || 'eval';
if (!host || !auth) {
  console.log('Langfuse: LANGFUSE_HOST / LANGFUSE_AUTH_B64 not set, skipping.');
  process.exit(0);
}

const data = JSON.parse(fs.readFileSync(process.argv[2] || 'results.json', 'utf8'));
// The run's name (eval-<model>-<date>-<random>, set by cargo xtask via RUN_NAME); Promptfoo's own
// eval id is kept in metadata. Old run files without a name fall back to Promptfoo's id.
const evalId = process.env.RUN_NAME || data.runName || data.evalId;
const promptfooEvalId = data.evalId;
const runKind = process.env.RUN_KIND || data.runKind || 'eval';
const rows = data.results?.results ?? [];
const tracesById = new Map((data.traces ?? []).map((t) => [t.traceId, t]));
const AGENT_SPAN = /^(invoke_agent|chat|execute_tool) /;
// Set by syncDataset(): { id, name, datasetId } of this run's experiment, or null.
let experiment = null;

const headers = {
  Authorization: `Basic ${auth}`,
  'Content-Type': 'application/json',
  'x-langfuse-ingestion-version': '4',
};

// ---------------------------------------------------------------------------------------
// helpers

const str = (v) => (typeof v === 'string' ? v : JSON.stringify(v));

function anyValue(v) {
  if (Array.isArray(v)) return { arrayValue: { values: v.map(anyValue) } };
  if (typeof v === 'boolean') return { boolValue: v };
  if (typeof v === 'number') return Number.isInteger(v) ? { intValue: String(v) } : { doubleValue: v };
  return { stringValue: str(v) };
}

const toAttributes = (obj) =>
  Object.entries(obj)
    .filter(([, v]) => v !== undefined && v !== null)
    .map(([key, value]) => ({ key, value: anyValue(value) }));

const nanos = (ms) => String(BigInt(Math.round(Number(ms) * 1000)) * 1000n);

function agentModel(trace) {
  const chat = (trace?.spans ?? []).find((s) => s.attributes?.['gen_ai.operation.name'] === 'chat');
  return chat?.attributes?.['gen_ai.request.model'];
}

function verdictText(r) {
  return (r.gradingResult?.componentResults ?? [])
    .map((c) => `${c.pass ? 'PASS' : 'FAIL'} ${c.assertion?.metric ? `[${c.assertion.metric}] ` : ''}${c.assertion?.type}: ${c.reason ?? ''}`)
    .join('\n');
}

// ---------------------------------------------------------------------------------------
// 1. Promptfoo spans -> OTLP

function promptfooSpans(r) {
  const trace = tracesById.get(r.traceId);
  if (!trace) return [];
  const spans = trace.spans.filter((s) => !AGENT_SPAN.test(s.name));
  const model = agentModel(trace);
  const task = r.vars?.task ?? r.prompt?.raw;
  const answer = r.response?.output;
  const components = r.gradingResult?.componentResults ?? [];

  // Grader spans and componentResults are in assertion order; pair them, checking the type.
  const graders = spans.filter((s) => s.attributes?.['promptfoo.span.role'] === 'grader').sort((a, b) => a.startTime - b.startTime);
  const graderInfo = new Map();
  graders.forEach((g, i) => {
    const c = components[i];
    if (c && c.assertion?.type === g.attributes['promptfoo.grader.id']) graderInfo.set(g.spanId, c);
  });

  return spans.map((s) => {
    const role = s.attributes?.['promptfoo.span.role'];
    const extra = {};
    if (role === 'test_case') {
      Object.assign(extra, {
        'langfuse.trace.name': r.testCase?.description ?? `test ${r.testIdx}`,
        'langfuse.session.id': evalId,
        'langfuse.trace.tags': [
          'promptfoo', runKind, r.success ? 'pass' : 'fail', ...(model ? [model] : []),
          ...(data.runMeta ? [`scope:${data.runMeta.scope}`, `x${data.runMeta.trials}`, ...(data.runMeta.git?.dirty ? ['dirty'] : [])] : []),
        ],
        'langfuse.trace.metadata.eval_id': evalId,
        'langfuse.trace.metadata.promptfoo_eval_id': promptfooEvalId,
        'langfuse.trace.metadata.run_kind': runKind,
        'langfuse.trace.metadata.test': r.testCase?.description,
        'langfuse.trace.metadata.test_index': r.testIdx,
        'langfuse.trace.metadata.repeat_index': r.repeatIndex ?? 0,
        'langfuse.trace.metadata.agent_model': model,
        // Run metadata from cargo xtask (scope, trials, commit): filterable in Langfuse.
        'langfuse.trace.metadata.scope': data.runMeta?.scope ?? null,
        'langfuse.trace.metadata.trials': data.runMeta?.trials ?? null,
        'langfuse.trace.metadata.git_commit': data.runMeta?.git?.commit ?? null,
        'langfuse.trace.metadata.git_dirty': data.runMeta?.git?.dirty ?? null,
        'langfuse.trace.metadata.label': data.runMeta?.label ?? null,
        'langfuse.trace.metadata.passed': r.success,
        'langfuse.observation.type': 'chain',
        'input.value': str({ task, vars: r.vars }),
        'output.value': str({ answer, passed: r.success, score: r.score, assertions: verdictText(r).split('\n') }),
      });
    } else if (role === 'target') {
      Object.assign(extra, { 'input.value': str(task), 'output.value': str(answer) });
    } else if (role === 'grader') {
      const c = graderInfo.get(s.spanId);
      Object.assign(extra, {
        'langfuse.observation.type': 'evaluator',
        ...(c && {
          'input.value': str({ type: c.assertion.type, metric: c.assertion.metric, value: c.assertion.value }),
          'output.value': str({ pass: c.pass, score: c.score, reason: c.reason }),
        }),
      });
    }
    // Experiment link: on every Promptfoo span of the trial; description/expected output on the root only.
    const rootId = rootSpanId(r.traceId);
    if (experiment && rootId && r.testCase?.description) {
      Object.assign(extra, {
        'langfuse.experiment.id': experiment.id,
        'langfuse.experiment.name': experiment.name,
        'langfuse.experiment.dataset.id': experiment.datasetId,
        'langfuse.experiment.item.id': itemIdFor(r.testCase.description),
        'langfuse.experiment.item.root_observation_id': rootId,
        'langfuse.experiment.metadata': str({ evalId, agentModel: model, source: 'promptfoo', ...(data.runMeta ?? {}) }),
        'langfuse.experiment.item.metadata': str({ test: r.testCase.description, repeatIndex: r.repeatIndex ?? 0, passed: r.success }),
        ...(role === 'test_case' && {
          'langfuse.experiment.description': experiment.description,
          'langfuse.experiment.item.expected_output': str(r.vars?.expect ?? null),
        }),
      });
    }
    return {
      traceId: s.traceId ?? r.traceId,
      spanId: s.spanId,
      ...(s.parentSpanId && { parentSpanId: s.parentSpanId }),
      name: role === 'test_case' ? `eval: ${r.testCase?.description ?? 'test'}` : s.name,
      kind: role === 'target' ? 3 : 1, // CLIENT for the HTTP call, INTERNAL otherwise
      startTimeUnixNano: nanos(s.startTime),
      endTimeUnixNano: nanos(s.endTime ?? s.startTime),
      attributes: toAttributes({ ...s.attributes, ...extra }),
      status: { code: s.statusCode === 2 ? 2 : 1, ...(s.statusMessage && { message: s.statusMessage }) },
    };
  });
}

async function pushSpans() {
  const spans = rows.flatMap((r) => promptfooSpans(r).map((s) => ({ ...s, traceId: r.traceId })));
  if (spans.length === 0) return 'no Promptfoo spans in results.json';
  const body = {
    resourceSpans: [
      {
        resource: {
          attributes: toAttributes({
            'service.name': 'promptfoo',
            'deployment.environment.name': environment,
          }),
        },
        scopeSpans: [{ scope: { name: 'promptfoo-eval' }, spans }],
      },
    ],
  };
  const res = await fetch(`${host}/api/public/otel/v1/traces`, { method: 'POST', headers, body: JSON.stringify(body) });
  return res.ok ? `${spans.length} Promptfoo spans sent` : `span export failed: HTTP ${res.status} ${(await res.text()).slice(0, 300)}`;
}

// ---------------------------------------------------------------------------------------
// 2. Scores

function scoresFor(r) {
  const traceId = r.traceId || r.response?.metadata?.x_agent?.trace_id;
  if (!traceId) return [];
  const model = agentModel(tracesById.get(traceId));
  const context = {
    source: 'promptfoo',
    evalId,
    test: r.testCase?.description,
    testIdx: r.testIdx,
    repeatIndex: r.repeatIndex ?? 0,
    agentModel: model,
    task: r.vars?.task,
  };
  const id = (name) => `pf-${evalId}-${r.id}-${name}`.replace(/[^A-Za-z0-9_.-]/g, '_');
  const describe = (c) => ({ type: c.assertion?.type, value: c.assertion?.value, pass: c.pass, reason: c.reason });
  // Attach to the trial's root observation ("eval: <test>"): Langfuse v4's UI is observation-centric
  // and shows scores on the observation they belong to. A trace-only score is stored but easy to miss.
  const observationId = rootSpanId(traceId);
  const subject = { traceId, ...(observationId && { observationId }) };

  const components = r.gradingResult?.componentResults ?? [];
  const scores = [
    {
      id: id('pass'),
      ...subject,
      environment,
      dataType: 'BOOLEAN',
      name: 'promptfoo.pass',
      value: r.success ? 1 : 0,
      comment: `${r.testCase?.description} (repeat ${r.repeatIndex ?? 0}, ${model ?? 'unknown model'})\n${verdictText(r)}`,
      metadata: { ...context, assertions: components.map(describe) },
    },
  ];

  const byMetric = new Map();
  for (const c of components) {
    const metric = c.assertion?.metric || c.assertion?.type || 'assertion';
    if (!byMetric.has(metric)) byMetric.set(metric, []);
    byMetric.get(metric).push(c);
  }
  for (const [metric, parts] of byMetric) {
    const pass = parts.every((c) => c.pass);
    scores.push({
      id: id(metric),
      ...subject,
      environment,
      dataType: 'BOOLEAN',
      name: `promptfoo.${metric}`,
      value: pass ? 1 : 0,
      comment: parts.map((c) => `${c.pass ? 'PASS' : 'FAIL'} ${c.assertion?.type}: ${c.reason ?? ''}`).join('\n'),
      metadata: { ...context, metric, assertions: parts.map(describe) },
    });
  }
  return scores;
}

// ---------------------------------------------------------------------------------------
// 3. Dataset: the Promptfoo test cases mirrored as Langfuse dataset items (upsert by id).
//    Source of truth stays evaluation/eval-harness/promptfooconfig.yaml; cases removed there are archived here.

const slug = (s) => String(s).toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');
const datasetName = process.env.LANGFUSE_DATASET || slug(data.config?.description || 'promptfoo-evals');
const itemIdFor = (description) => `${datasetName}:${slug(description)}`;

async function api(method, path, body) {
  const res = await fetch(`${host}/api/public${path}`, { method, headers, ...(body && { body: JSON.stringify(body) }) });
  const text = await res.text();
  if (!res.ok) throw new Error(`${method} ${path}: HTTP ${res.status} ${text.slice(0, 200)}`);
  return text ? JSON.parse(text) : {};
}

async function syncDataset() {
  const tests = (data.config?.tests ?? []).filter((t) => t && typeof t === 'object' && t.description);
  if (tests.length === 0) return null;
  const dataset = await api('POST', '/v2/datasets', {
    name: datasetName,
    description: `${data.config?.description ?? 'Promptfoo eval'}: test cases from evaluation/eval-harness/promptfooconfig.yaml`,
    metadata: { source: 'promptfoo', config: 'evaluation/eval-harness/promptfooconfig.yaml' },
  });
  const defaultAssertions = data.config?.defaultTest?.assert ?? [];
  const wanted = new Set();
  for (const t of tests) {
    const id = itemIdFor(t.description);
    wanted.add(id);
    await api('POST', '/dataset-items', {
      datasetName,
      id,
      input: { task: t.vars?.task, vars: t.vars },
      expectedOutput: t.vars?.expect ?? null,
      metadata: { description: t.description, assertions: t.assert ?? [], defaultAssertions },
      status: 'ACTIVE',
    });
  }
  // Archive items whose test case no longer exists in the config.
  const existing = await api('GET', `/dataset-items?datasetName=${encodeURIComponent(datasetName)}&limit=100`);
  let archived = 0;
  for (const item of existing.data ?? []) {
    if (!wanted.has(item.id) && item.status !== 'ARCHIVED') {
      await api('POST', '/dataset-items', { datasetName, id: item.id, input: item.input, status: 'ARCHIVED' });
      archived++;
    }
  }
  return { id: dataset.id, name: datasetName, items: wanted.size, archived };
}

function rootSpanId(traceId) {
  const spans = tracesById.get(traceId)?.spans ?? [];
  return spans.find((s) => s.attributes?.['promptfoo.span.role'] === 'test_case')?.spanId;
}

// Run-level scores on the session (session id = eval id): pass rate, pass@k, pass^k.
function sessionScores() {
  const byTask = new Map();
  for (const r of rows) {
    const key = r.testCase?.description ?? `test ${r.testIdx}`;
    if (!byTask.has(key)) byTask.set(key, []);
    byTask.get(key).push(Boolean(r.success));
  }
  const tasks = [...byTask.entries()];
  if (tasks.length === 0) return [];
  const k = Math.max(...tasks.map(([, t]) => t.length));
  const trials = rows.length;
  const passed = rows.filter((r) => r.success).length;
  const atK = tasks.filter(([, t]) => t.some(Boolean)).length;
  const hatK = tasks.filter(([, t]) => t.every(Boolean)).length;
  const table = tasks.map(([task, t]) => `${t.filter(Boolean).length}/${t.length}  ${task}`).join('\n');
  const model = agentModel(tracesById.get(rows[0]?.traceId));
  const base = {
    environment,
    dataType: 'NUMERIC',
    metadata: { source: 'promptfoo', evalId, agentModel: model, tasks: tasks.length, trialsPerTask: k, trials, passed },
  };
  const runScores = (subject, prefix) => {
    const sid = (name) => `pf-${evalId}-${prefix}-${name}`.replace(/[^A-Za-z0-9_.-]/g, '_');
    return [
      { ...base, ...subject, id: sid('pass_rate'), name: 'promptfoo.pass_rate', value: passed / trials,
        comment: `${passed}/${trials} trials passed (${model ?? 'unknown model'})\n${table}` },
      { ...base, ...subject, id: sid('pass_at_k'), name: `promptfoo.pass@k`, value: atK / tasks.length,
        comment: `${atK}/${tasks.length} tasks passed at least once in ${k} trials\n${table}` },
      { ...base, ...subject, id: sid('pass_hat_k'), name: `promptfoo.pass^k`, value: hatK / tasks.length,
        comment: `${hatK}/${tasks.length} tasks passed all ${k} trials\n${table}` },
    ];
  };
  return [
    ...runScores({ sessionId: evalId }, 'session'),
    // Experiment-level scores: Langfuse v4 attaches run scores via datasetRunId = experiment id.
    ...(experiment ? runScores({ datasetRunId: experiment.id }, 'experiment') : []),
  ];
}

async function pushScores() {
  const scores = [...rows.flatMap(scoresFor), ...sessionScores()];
  let ok = 0;
  const failures = [];
  for (const s of scores) {
    const res = await fetch(`${host}/api/public/scores`, { method: 'POST', headers, body: JSON.stringify(s) });
    if (res.ok) ok++;
    else failures.push(`${s.name} on ${s.traceId ?? s.sessionId ?? s.datasetRunId}: HTTP ${res.status} ${(await res.text()).slice(0, 200)}`);
  }
  return { summary: `${ok}/${scores.length} scores pushed`, failures };
}

async function main() {
  // Dataset first: the experiment attributes on the spans need the dataset id.
  let datasetInfo = 'no dataset (no test cases in results)';
  try {
    const ds = await syncDataset();
    if (ds) {
      const model = agentModel(tracesById.get(rows[0]?.traceId));
      const trialsPerTask = Math.max(1, ...rows.map((r) => (r.repeatIndex ?? 0) + 1));
      experiment = {
        // Stable per (dataset, eval run), so re-publishing a run updates the same experiment.
        id: require('crypto').createHash('sha256').update(JSON.stringify(['promptfoo-experiment-v1', ds.id, evalId])).digest('hex').slice(0, 16),
        name: evalId,
        datasetId: ds.id,
        description: `${runKind === 'redteam' ? 'Red-team run' : 'Eval run'} ${evalId} (Promptfoo ${promptfooEvalId}): ${rows.length} trials, ${trialsPerTask} per test case, agent model ${model ?? 'unknown'}`,
      };
      datasetInfo = `dataset "${ds.name}" (${ds.items} items${ds.archived ? `, ${ds.archived} archived` : ''}), experiment "${experiment.name}"`;
    }
  } catch (e) {
    datasetInfo = `dataset sync failed (${e.message}); spans and scores sent without experiment link`;
  }
  const spans = await pushSpans();
  const { summary, failures } = await pushScores();
  console.log(`Langfuse (eval ${evalId}, session = eval id): ${spans}; ${summary} for ${rows.length} trials; ${datasetInfo}.`);
  failures.slice(0, 5).forEach((f) => console.log(`  failed: ${f}`));
}

main().catch((e) => console.log(`Langfuse: push failed: ${e.message}`));
