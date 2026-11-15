#!/bin/sh
# One eval run, inside the promptfoo container:
#   docker compose -p kraki --profile eval run --rm --use-aliases promptfoo
# (--use-aliases: the Collector sends spans to "promptfoo:4319", which only resolves with it)
#   1. promptfoo eval -> /out/runs/<RUN_NAME>.json (and /out/results.json, the latest)
#   2. pass@k / pass^k summary
#   3. publish to Langfuse (skipped when LANGFUSE_HOST is not reachable)
# Exit code: promptfoo's (non-zero when any trial failed).
set -u
RUN_NAME="${RUN_NAME:-eval-local-$(date -u +%Y-%m-%d)-$(head -c3 /dev/urandom | od -An -tx1 | tr -d ' \n')}"
SAFE_NAME=$(echo "$RUN_NAME" | tr ':' '_')
mkdir -p /out/runs

promptfoo eval -c "${CONFIG:-/evals/promptfooconfig.yaml}" --no-cache --no-share --no-progress-bar ${REPEAT:+--repeat $REPEAT} ${FILTER:+--filter-pattern "$FILTER"} -o /out/results.json
rc=$?

# Stamp the run name and kind into the results, then keep a copy per run.
node -e '
  const fs = require("fs");
  const f = "/out/results.json";
  const d = JSON.parse(fs.readFileSync(f, "utf8"));
  d.runName = process.env.RUN_NAME; d.runKind = process.env.RUN_KIND || "eval";
  // Scope, trials, commit, versions, model digest... from cargo xtask (what the name leaves out).
  try { d.runMeta = JSON.parse(process.env.RUN_META || "null"); } catch { d.runMeta = null; }
  fs.writeFileSync(f, JSON.stringify(d));
'
cp /out/results.json "/out/runs/$SAFE_NAME.json"

node /evals/passk.js /out/results.json
if wget -q -O /dev/null "${LANGFUSE_HOST:-http://langfuse-web:3000}/api/public/health" 2>/dev/null; then
  node /evals/push_langfuse_scores.js /out/results.json
else
  echo "Langfuse not reachable: skipping publishing (start the observability profile to publish)."
fi
echo "run kept as evaluation/eval-results/runs/$SAFE_NAME.json"
exit $rc
