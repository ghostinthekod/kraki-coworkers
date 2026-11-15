//! Who may ask for a run token on the production path (ADR 0010, docs/tickets/P4-03): one of the
//! platform's agent workers, proven by a Keycloak access token issued to the `coworker-worker`
//! client for the audience `run-token-service`.
//!
//! The token is checked here, not trusted: signature against Keycloak's published keys (JWKS,
//! RS256), issuer, audience, expiry, and the client it was issued to (`azp`). Any other client of
//! the realm, a person's login, or a token from another realm is refused with 401.

use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;
use std::collections::HashMap;
use tokio::sync::RwLock;

pub const AUDIENCE: &str = "run-token-service";

pub struct WorkerLogin {
    http: reqwest::Client,
    issuer: String,
    /// Clients allowed to ask for run tokens (ADR 0010: the worker pool; in production also other
    /// platform services on a short list).
    clients: Vec<String>,
    /// kid -> key, from the realm's JWKS; refreshed when a token names a key we don't know.
    keys: RwLock<HashMap<String, DecodingKey>>,
}

/// Why a worker login was not accepted.
#[derive(Debug)]
pub enum LoginError {
    /// Keycloak couldn't be reached (an outage: 503).
    Unavailable(String),
    /// Not a valid token of an allowed client (401).
    Refused(String),
}

#[derive(Debug, Deserialize)]
struct Claims {
    #[serde(default)]
    azp: Option<String>,
}

#[derive(Deserialize)]
struct Jwks {
    keys: Vec<Jwk>,
}

#[derive(Deserialize)]
struct Jwk {
    kid: Option<String>,
    kty: String,
    #[serde(default)]
    alg: Option<String>,
    #[serde(default, rename = "use")]
    use_: Option<String>,
    #[serde(default)]
    n: Option<String>,
    #[serde(default)]
    e: Option<String>,
}

impl WorkerLogin {
    pub fn new(http: reqwest::Client, issuer: String, clients: Vec<String>) -> Self {
        WorkerLogin { http, issuer, clients, keys: RwLock::new(HashMap::new()) }
    }

    async fn refresh_keys(&self) -> Result<(), String> {
        let url = format!("{}/protocol/openid-connect/certs", self.issuer);
        let jwks: Jwks = self.http.get(&url).send().await.map_err(|e| format!("Keycloak unreachable: {e}"))?.json().await.map_err(|e| format!("Keycloak keys: {e}"))?;
        let mut keys = HashMap::new();
        for k in jwks.keys {
            if k.kty != "RSA" || k.use_.as_deref().is_some_and(|u| u != "sig") || k.alg.as_deref().is_some_and(|a| a != "RS256") {
                continue;
            }
            if let (Some(kid), Some(n), Some(e)) = (k.kid, k.n, k.e)
                && let Ok(key) = DecodingKey::from_rsa_components(&n, &e) {
                    keys.insert(kid, key);
                }
        }
        *self.keys.write().await = keys;
        Ok(())
    }

    async fn key(&self, kid: &str) -> Result<Option<DecodingKey>, String> {
        if let Some(k) = self.keys.read().await.get(kid) {
            return Ok(Some(k.clone()));
        }
        self.refresh_keys().await?;
        Ok(self.keys.read().await.get(kid).cloned())
    }

    /// The client the token was issued to, if it is a valid token of an allowed client.
    pub async fn verify(&self, token: &str) -> Result<String, LoginError> {
        let refused = |why: &str| LoginError::Refused(why.into());
        let header = decode_header(token).map_err(|_| refused("not a Keycloak token"))?;
        if header.alg != Algorithm::RS256 {
            return Err(refused("not an RS256 token"));
        }
        let kid = header.kid.ok_or_else(|| refused("the token names no key"))?;
        let key = self.key(&kid).await.map_err(LoginError::Unavailable)?.ok_or_else(|| refused("the token's key isn't one of the realm's keys"))?;
        check(token, &key, &self.issuer, &self.clients).map_err(LoginError::Refused)
    }
}

/// The checks after the key is known (pure, so it is unit-tested).
fn check(token: &str, key: &DecodingKey, issuer: &str, clients: &[String]) -> Result<String, String> {
    let mut v = Validation::new(Algorithm::RS256);
    v.set_issuer(&[issuer]);
    v.set_audience(&[AUDIENCE]);
    v.set_required_spec_claims(&["exp", "iss", "aud"]);
    v.leeway = 30;
    let data = decode::<Claims>(token, key, &v).map_err(|e| format!("token refused: {e}"))?;
    let client = data.claims.azp.unwrap_or_default();
    if !clients.iter().any(|c| c == &client) {
        return Err(format!("the token belongs to `{client}`, which may not ask for run tokens"));
    }
    Ok(client)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jsonwebtoken::{EncodingKey, Header, encode};
    use serde_json::json;

    // A throwaway RSA key for these tests only.
    const PRIVATE: &str = include_str!("../tests/test-rsa-key.pem");
    const PUBLIC: &str = include_str!("../tests/test-rsa-key.pub.pem");
    const ISS: &str = "http://keycloak:8080/realms/foo";

    fn token(claims: serde_json::Value) -> String {
        let mut h = Header::new(Algorithm::RS256);
        h.kid = Some("k1".into());
        encode(&h, &claims, &EncodingKey::from_rsa_pem(PRIVATE.as_bytes()).unwrap()).unwrap()
    }

    fn claims(over: serde_json::Value) -> serde_json::Value {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let mut c = json!({ "iss": ISS, "aud": ["run-token-service", "account"], "azp": "coworker-worker", "exp": now + 300, "iat": now });
        if let (serde_json::Value::Object(a), serde_json::Value::Object(b)) = (&mut c, over) {
            a.extend(b);
        }
        c
    }

    fn checked(over: serde_json::Value) -> Result<String, String> {
        check(&token(claims(over)), &DecodingKey::from_rsa_pem(PUBLIC.as_bytes()).unwrap(), ISS, &["coworker-worker".into()])
    }

    #[test]
    fn the_worker_pool_token_is_accepted() {
        assert_eq!(checked(json!({})), Ok("coworker-worker".into()));
    }

    #[test]
    fn other_clients_audiences_issuers_and_expired_tokens_are_refused() {
        assert!(checked(json!({ "azp": "coworker-console" })).unwrap_err().contains("coworker-console"));
        assert!(checked(json!({ "aud": "account" })).is_err());
        assert!(checked(json!({ "iss": "http://keycloak:8080/realms/master" })).is_err());
        assert!(checked(json!({ "exp": 1_000_000 })).is_err());
    }
}
