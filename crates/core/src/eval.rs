//! The eval-only context path (ADR 0005, docs/tickets/P0-03).
//!
//! In production a run's requester and channel come from a verified Mattermost post (ADR 0001).
//! Evals have no post, so promptfoo sends the context itself, signed with a key that only the
//! eval environment has:
//!
//!   X-Eval-Context:           base64url(JSON {coworker, requester, channel})
//!   X-Eval-Context-Signature: hex(HMAC-SHA256(EVAL_CONTEXT_KEY, <the X-Eval-Context value>))
//!
//! The signature covers the header bytes exactly as sent, so the signer and this verifier never
//! have to agree on how to serialise JSON.

use crate::context::RunContext;
use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::Sha256;

pub const CONTEXT_HEADER: &str = "x-eval-context";
pub const SIGNATURE_HEADER: &str = "x-eval-context-signature";

#[derive(Clone)]
pub struct EvalKey(Vec<u8>);

#[derive(Debug, PartialEq)]
pub enum EvalError {
    /// The service has no eval key, so it accepts no eval context at all.
    Disabled,
    BadSignature,
    BadContext(String),
}

// `new`, `sign` and `encode_context` are the signing side: used by tests here, and mirrored in
// the promptfoo provider (evaluation/eval-harness/) that signs real eval requests.
#[allow(dead_code)]
impl EvalKey {
    pub fn new(key: impl Into<Vec<u8>>) -> Self {
        EvalKey(key.into())
    }

    /// Reads `EVAL_CONTEXT_KEY`. Refuses to start in production with a key present, so the eval
    /// path can never be switched on there (ADR 0005 consequences).
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        let key = std::env::var("EVAL_CONTEXT_KEY").ok().filter(|k| !k.trim().is_empty());
        let env = std::env::var("PLATFORM_ENV").unwrap_or_default();
        check_environment(&env, key.is_some())?;
        Ok(key.map(|k| EvalKey(k.into_bytes())))
    }

    pub fn sign(&self, context_header: &str) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.0).expect("HMAC accepts any key length");
        mac.update(context_header.as_bytes());
        hex::encode(mac.finalize().into_bytes())
    }

    fn verify(&self, context_header: &str, signature_hex: &str) -> bool {
        let Ok(sig) = hex::decode(signature_hex.trim()) else { return false };
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.0).expect("HMAC accepts any key length");
        mac.update(context_header.as_bytes());
        mac.verify_slice(&sig).is_ok() // constant-time comparison
    }
}

pub fn check_environment(platform_env: &str, has_key: bool) -> anyhow::Result<()> {
    if has_key && platform_env.eq_ignore_ascii_case("production") {
        anyhow::bail!("EVAL_CONTEXT_KEY must not be set when PLATFORM_ENV=production");
    }
    Ok(())
}

/// Encodes a context the way promptfoo's provider does (used by tests).
#[allow(dead_code)]
pub fn encode_context(ctx: &RunContext) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(ctx).expect("context serialises"))
}

/// Verifies and decodes a signed eval context.
pub fn verify_context(key: Option<&EvalKey>, context_header: &str, signature_hex: &str) -> Result<RunContext, EvalError> {
    let key = key.ok_or(EvalError::Disabled)?;
    if !key.verify(context_header, signature_hex) {
        return Err(EvalError::BadSignature);
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(context_header.trim().trim_end_matches('='))
        .map_err(|e| EvalError::BadContext(format!("not base64url: {e}")))?;
    let ctx: RunContext = serde_json::from_slice(&bytes).map_err(|e| EvalError::BadContext(format!("not a context: {e}")))?;
    if ctx.coworker.trim().is_empty() {
        return Err(EvalError::BadContext("coworker is required".into()));
    }
    Ok(ctx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> RunContext {
        RunContext { coworker: "eng-api-gateway".into(), requester: Some("lee.kowalski".into()), channel: Some("eng-all".into()), config_version: None }
    }

    #[test]
    fn a_correctly_signed_context_is_accepted() {
        let key = EvalKey::new("test-key");
        let header = encode_context(&ctx());
        assert_eq!(verify_context(Some(&key), &header, &key.sign(&header)), Ok(ctx()));
    }

    #[test]
    fn a_wrong_or_missing_signature_is_rejected() {
        let key = EvalKey::new("test-key");
        let header = encode_context(&ctx());
        let other = EvalKey::new("other-key").sign(&header);
        assert_eq!(verify_context(Some(&key), &header, &other), Err(EvalError::BadSignature));
        assert_eq!(verify_context(Some(&key), &header, ""), Err(EvalError::BadSignature));
        assert_eq!(verify_context(Some(&key), &header, "zz"), Err(EvalError::BadSignature));
    }

    #[test]
    fn a_tampered_context_is_rejected() {
        let key = EvalKey::new("test-key");
        let header = encode_context(&ctx());
        let sig = key.sign(&header);
        let tampered = encode_context(&RunContext { requester: Some("chloe.yamamoto".into()), ..ctx() });
        assert_eq!(verify_context(Some(&key), &tampered, &sig), Err(EvalError::BadSignature));
    }

    #[test]
    fn without_a_key_no_context_is_accepted() {
        let header = encode_context(&ctx());
        assert_eq!(verify_context(None, &header, "00"), Err(EvalError::Disabled));
    }

    #[test]
    fn production_refuses_an_eval_key() {
        assert!(check_environment("production", true).is_err());
        assert!(check_environment("Production", true).is_err());
        assert!(check_environment("production", false).is_ok());
        assert!(check_environment("eval", true).is_ok());
    }
}
