//! A small JSON HTTP client shared by the system adapters.

use serde_json::Value;
use std::time::Duration;

#[derive(Clone)]
pub struct Http {
    client: reqwest::Client,
    base: String,
    /// Headers on every request (the system's admin credential).
    auth: Vec<(String, String)>,
}

/// Why a call failed: the status (when there was a response) and a short message.
#[derive(Debug)]
pub struct HttpError {
    pub status: Option<u16>,
    pub message: String,
}

impl Http {
    pub fn new(base: &str, auth: Vec<(String, String)>) -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .build()
            .expect("HTTP client");
        Http { client, base: base.trim_end_matches('/').to_string(), auth }
    }

    async fn send(&self, path: &str, extra: &[(&str, &str)]) -> Result<reqwest::Response, HttpError> {
        let mut req = self.client.get(format!("{}{path}", self.base));
        for (k, v) in &self.auth {
            req = req.header(k, v);
        }
        for (k, v) in extra {
            req = req.header(*k, *v);
        }
        let resp = req.send().await.map_err(|e| HttpError { status: None, message: e.to_string() })?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(HttpError { status: Some(status.as_u16()), message: body.chars().take(200).collect() });
        }
        Ok(resp)
    }

    /// GET a JSON document, with optional extra headers (e.g. impersonation).
    pub async fn get(&self, path: &str, extra: &[(&str, &str)]) -> Result<Value, HttpError> {
        self.send(path, extra).await?.json().await.map_err(|e| HttpError { status: None, message: e.to_string() })
    }

    /// GET a text document (raw file contents).
    pub async fn get_text(&self, path: &str, extra: &[(&str, &str)]) -> Result<String, HttpError> {
        self.send(path, extra).await?.text().await.map_err(|e| HttpError { status: None, message: e.to_string() })
    }
}

pub fn env(name: &str) -> anyhow::Result<String> {
    std::env::var(name).map_err(|_| anyhow::anyhow!("{name} is required (run `cargo xtask bootstrap`)"))
}
