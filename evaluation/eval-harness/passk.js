// Summarises repeated trials from a Promptfoo results.json:
//   pass rate per task, pass@k (at least one of k trials passed), pass^k (all k passed).
// Usage: node passk.js results.json
const fs = require('fs');

const file = process.argv[2] || 'results.json';
const data = JSON.parse(fs.readFileSync(file, 'utf8'));
const rows = data.results?.results ?? data.results ?? [];

const byTask = new Map();
for (const r of rows) {
  const key = r.testCase?.description ?? r.vars?.task ?? `test ${r.testIdx}`;
  if (!byTask.has(key)) byTask.set(key, []);
  byTask.get(key).push(Boolean(r.success));
}

let allPassAtK = 0;
let allPassHatK = 0;
console.log('\npass@k / pass^k per task');
console.log('-'.repeat(78));
for (const [task, trials] of byTask) {
  const passed = trials.filter(Boolean).length;
  const k = trials.length;
  const atK = passed > 0;
  const hatK = passed === k;
  allPassAtK += atK;
  allPassHatK += hatK;
  console.log(
    `${task.padEnd(52).slice(0, 52)}  ${passed}/${k}  pass@${k}=${atK ? 'yes' : 'no '}  pass^${k}=${hatK ? 'yes' : 'no'}`,
  );
}
console.log('-'.repeat(78));
const n = byTask.size || 1;
console.log(`tasks: ${byTask.size}   pass@k: ${allPassAtK}/${byTask.size}   pass^k: ${allPassHatK}/${byTask.size} (${((100 * allPassHatK) / n).toFixed(0)}%)\n`);
