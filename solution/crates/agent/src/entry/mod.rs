//! Entry points: they turn an incoming request into one run of the use case, and its result
//! into a response.
//!
//! * [`http`]: the OpenAI-compatible API, the test entrance (the eval and red-team suites).
//! * [`worker`]: the queue worker, the production entrance (Mattermost, via the connector).

pub mod http;
pub mod worker;
