// Progress, one line per finished test (promptfoo extension hook `afterEach`). The container has no
// terminal, so promptfoo's own progress bar (--no-progress-bar in run.sh) can't show anything.
// PROGRESS_TOTAL (cases x trials) comes from cargo xtask; without it the total shows as "?".
const total = Number(process.env.PROGRESS_TOTAL) || 0;
// promptfoo loads this file at the first finished test, so the clock starts that test's
// latency earlier (approximately the run's start).
let started = null;
let done = 0;
let failed = 0;

const mmss = (ms) => {
  const s = Math.max(0, Math.round(ms / 1000));
  return s >= 60 ? `${Math.floor(s / 60)}m ${String(s % 60).padStart(2, '0')}s` : `${s}s`;
};

async function afterEach(context) {
  done++;
  const r = context.result ?? {};
  started ??= Date.now() - (r.latencyMs ?? 0);
  if (!r.success) failed++;
  const name = (context.test?.description ?? r.testCase?.description ?? 'test').slice(0, 70);
  const took = r.latencyMs != null ? ` (${(r.latencyMs / 1000).toFixed(1)}s)` : '';
  const elapsed = Date.now() - started;
  const left = total > done ? ` · ~${mmss((elapsed / done) * (total - done))} left` : '';
  const width = String(total || done).length;
  console.log(`[${String(done).padStart(width)}/${total || '?'}] ${r.success ? 'pass' : 'FAIL'}  ${name}${took} · ${mmss(elapsed)} elapsed${left}${failed ? ` · ${failed} failed so far` : ''}`);
  return context;
}

module.exports = { afterEach };
