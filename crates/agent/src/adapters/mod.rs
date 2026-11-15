//! Adapters: the outside world, behind the ports.
//!
//! * [`llm`]: model backends (an OpenAI-compatible endpoint, or the mock).
//! * [`gateway`]: tools as calls to the gateway's MCP endpoint with a run token (ADR 0001).
//! * [`token_service`]: the run token for a Mattermost post (ADR 0009, worker only).
//! * [`keycloak`]: the worker pool's login (ADR 0010).
//! * [`classifier`]: the prompt-injection classifier on ONNX Runtime.
//! * [`audit`]: guard verdicts and intake refusals as audit events (ADR 0013).
//! * [`progress`]: progress steps published on core NATS (ADR 0016).

pub mod audit;
pub mod classifier;
pub mod gateway;
pub mod keycloak;
pub mod llm;
pub mod progress;
pub mod token_service;
