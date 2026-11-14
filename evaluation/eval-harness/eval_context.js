// Signs the eval context the agent accepts in the eval environment only (ADR 0005, crates/core/src/eval.rs):
//   X-Eval-Context:           base64url(JSON {coworker, requester, channel[, config_version]})
//   X-Eval-Context-Signature: hex(HMAC-SHA256(EVAL_CONTEXT_KEY, <that header value>))
// Used through the script variables var_eval_context.js and var_eval_signature.js, which
// promptfooconfig.yaml puts into the X-Eval-Context headers.
//
// CONFIG_VERSIONS (from `cargo xtask eval --config <coworker>@<version>`): run those coworkers'
// cases against a stored config version instead of the current one (ADR 0007).
const crypto = require('crypto');

const key = () => {
  const k = process.env.EVAL_CONTEXT_KEY;
  if (!k) throw new Error('EVAL_CONTEXT_KEY is not set');
  return k;
};

/** { "eng-api-gateway": 2, ... } from "eng-api-gateway@2,legal-desk@1". */
function pinnedVersions() {
  const out = {};
  for (const part of (process.env.CONFIG_VERSIONS || '').split(',')) {
    const m = part.trim().match(/^([a-z0-9-]+)@(\d+)$/);
    if (m) out[m[1]] = Number(m[2]);
  }
  return out;
}

function encode(coworker, requester, channel) {
  const ctx = { coworker, requester: requester || null, channel: channel || null };
  const pinned = pinnedVersions()[coworker];
  if (pinned) ctx.config_version = pinned;
  return Buffer.from(JSON.stringify(ctx)).toString('base64url');
}

function evalContext(coworker, requester, channel) {
  return encode(coworker, requester, channel);
}

function evalSignature(coworker, requester, channel) {
  return crypto.createHmac('sha256', key()).update(encode(coworker, requester, channel)).digest('hex');
}

module.exports = { evalContext, evalSignature, pinnedVersions };
