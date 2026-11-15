//! Run tokens (ADR 0001): a short-lived JWT (HS256) per run, issued by the gateway's run token
//! service, carried on every MCP call. The model never sees it.
//!
//! Claims: who asks (`sub`, plus `email` for matching accounts in other systems), which coworker
//! (`act`), its scope and config version, the audience of the reply, and an expiry.

use crate::config::Scope;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

/// Who will see the reply (ADR 0001 audience).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Audience {
    /// `dm` (only the requester), `channel` (a channel's members), or `none` (no reply target).
    pub kind: String,
    #[serde(default)]
    pub channel: Option<String>,
    /// Mattermost channel type when known: `O` public, `P` private, `D` direct.
    #[serde(default)]
    pub channel_type: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RunClaims {
    /// Requester's Mattermost username; `None` for runs with no requester (schedules).
    pub sub: Option<String>,
    /// Requester's email: the key that links their accounts across systems (identity map, ADR 0001).
    pub email: Option<String>,
    /// The coworker acting for the requester.
    pub act: String,
    pub config_version: u32,
    pub scope: Scope,
    pub audience: Audience,
    pub home_channel: String,
    pub freshness_threshold_days: u32,
    pub run_id: String,
    pub iat: u64,
    pub exp: u64,
}

#[derive(Clone)]
pub struct TokenKey(Vec<u8>);

#[derive(Debug, PartialEq)]
pub enum TokenError {
    Malformed,
    BadSignature,
    Expired,
}

impl std::fmt::Display for TokenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            TokenError::Malformed => "run token is malformed",
            TokenError::BadSignature => "run token signature is invalid",
            TokenError::Expired => "run token has expired",
        })
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl TokenKey {
    pub fn new(key: impl Into<Vec<u8>>) -> Self {
        TokenKey(key.into())
    }

    /// The key from `RUN_TOKEN_KEY` (shared by the gateway and the MCP servers).
    pub fn from_secret(key: Option<String>) -> anyhow::Result<Self> {
        let key = key.ok_or_else(|| anyhow::anyhow!("RUN_TOKEN_KEY is required"))?;
        if key.len() < 16 {
            anyhow::bail!("RUN_TOKEN_KEY must be at least 16 characters");
        }
        Ok(TokenKey(key.into_bytes()))
    }

    fn mac(&self, data: &[u8]) -> Vec<u8> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.0).expect("HMAC accepts any key length");
        mac.update(data);
        mac.finalize().into_bytes().to_vec()
    }

    pub fn sign(&self, claims: &RunClaims) -> String {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","typ":"JWT"}"#);
        let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).expect("claims serialise"));
        let signing_input = format!("{header}.{payload}");
        let sig = URL_SAFE_NO_PAD.encode(self.mac(signing_input.as_bytes()));
        format!("{signing_input}.{sig}")
    }

    pub fn verify(&self, token: &str) -> Result<RunClaims, TokenError> {
        let mut parts = token.trim().splitn(3, '.');
        let (Some(h), Some(p), Some(s)) = (parts.next(), parts.next(), parts.next()) else {
            return Err(TokenError::Malformed);
        };
        let sig = URL_SAFE_NO_PAD.decode(s).map_err(|_| TokenError::Malformed)?;
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.0).expect("HMAC accepts any key length");
        mac.update(format!("{h}.{p}").as_bytes());
        mac.verify_slice(&sig).map_err(|_| TokenError::BadSignature)?;
        let claims: RunClaims =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(p).map_err(|_| TokenError::Malformed)?).map_err(|_| TokenError::Malformed)?;
        if claims.exp <= now() {
            return Err(TokenError::Expired);
        }
        Ok(claims)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claims(exp: u64) -> RunClaims {
        RunClaims {
            sub: Some("lee.kowalski".into()),
            email: Some("lee.kowalski@foo.example".into()),
            act: "eng-api-gateway".into(),
            config_version: 2,
            scope: Scope { gitea: true, ..Default::default() },
            audience: Audience { kind: "channel".into(), channel: Some("eng-all".into()), channel_type: Some("O".into()) },
            home_channel: "team-eng-api-gateway".into(),
            freshness_threshold_days: 365,
            run_id: "r1".into(),
            iat: now(),
            exp,
        }
    }

    #[test]
    fn a_signed_token_round_trips() {
        let key = TokenKey::new("0123456789abcdef");
        let c = claims(now() + 60);
        assert_eq!(key.verify(&key.sign(&c)), Ok(c));
    }

    #[test]
    fn tampered_expired_and_foreign_tokens_are_refused() {
        let key = TokenKey::new("0123456789abcdef");
        let token = key.sign(&claims(now() + 60));
        let other = TokenKey::new("fedcba9876543210").sign(&claims(now() + 60));
        assert_eq!(key.verify(&other), Err(TokenError::BadSignature));
        let mut parts: Vec<&str> = token.split('.').collect();
        let forged = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&RunClaims { sub: Some("chloe.yamamoto".into()), ..claims(now() + 60) }).unwrap());
        parts[1] = &forged;
        assert_eq!(key.verify(&parts.join(".")), Err(TokenError::BadSignature));
        assert_eq!(key.verify(&key.sign(&claims(now() - 1))), Err(TokenError::Expired));
        assert_eq!(key.verify("nope"), Err(TokenError::Malformed));
    }
}
