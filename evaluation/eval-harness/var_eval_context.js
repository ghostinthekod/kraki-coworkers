// promptfoo script variable: the base64url eval context for this case's coworker, requester and
// channel (see eval_context.js). promptfoo calls it with (varName, prompt, otherVars).
const { evalContext } = require('./eval_context');

module.exports = (_varName, _prompt, vars) => ({ output: evalContext(vars.coworker, vars.requester, vars.channel) });
