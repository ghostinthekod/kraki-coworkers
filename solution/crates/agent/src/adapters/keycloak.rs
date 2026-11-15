//! The worker pool's Keycloak login (ADR 0010): client credentials for `coworker-worker`.

use crate::settings::WorkerSettings;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

pub struct KeycloakLogin {
    token_url: String,
    client_id: String,
    secret: String,
    cached: Mutex<Option<(String, Instant)>>,
}

impl KeycloakLogin {
    pub fn new(settings: &WorkerSettings) -> Self {
        KeycloakLogin {
            token_url: format!("{}/protocol/openid-connect/token", settings.keycloak_issuer),
            client_id: settings.client_id.clone(),
            secret: settings.client_secret.clone(),
            cached: Mutex::new(None),
        }
    }

    /// A valid access token: the cached one, or a new one when it has less than 30 s left.
    pub async fn token(&self, http: &reqwest::Client) -> anyhow::Result<String> {
        let mut cached = self.cached.lock().await;
        if let Some((t, until)) = cached.as_ref()
            && Instant::now() < *until
        {
            return Ok(t.clone());
        }
        let resp = http
            .post(&self.token_url)
            .form(&[
                ("grant_type", "client_credentials"),
                ("client_id", self.client_id.as_str()),
                ("client_secret", self.secret.as_str()),
            ])
            .send()
            .await?;
        if !resp.status().is_success() {
            anyhow::bail!("login as {} refused: {}", self.client_id, resp.status());
        }
        let body: serde_json::Value = resp.json().await?;
        let token = body["access_token"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("no access_token"))?
            .to_string();
        let lifetime = body["expires_in"]
            .as_u64()
            .unwrap_or(300)
            .saturating_sub(30);
        *cached = Some((
            token.clone(),
            Instant::now() + Duration::from_secs(lifetime),
        ));
        tracing::info!(client = %self.client_id, valid_secs = lifetime, "logged in to Keycloak");
        Ok(token)
    }

    /// Drops the cached token, so the next call logs in again.
    pub async fn forget(&self) {
        *self.cached.lock().await = None;
    }
}
