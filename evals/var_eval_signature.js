// promptfoo script variable: the HMAC signature of this case's eval context (see eval_context.js).
const { evalSignature } = require('./eval_context');

module.exports = (_varName, _prompt, vars) => ({ output: evalSignature(vars.coworker, vars.requester, vars.channel) });
