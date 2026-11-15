//! The run token for a Mattermost post (ADR 0001, 0009): the worker sends only the post id; the
//! service reads who asked, where and what from Mattermost, and answers with a token scoped to
//! that person and the coworker's config version.

use crate::observability::current_traceparent;
use serde::Deserialize;

/// What the token service hands a worker for one job.
#[derive(Debug, Deserialize)]
pub struct Grant {
    pub token: String,
    pub question: String,
    #[serde(default)]
    pub requester: Option<String>,
    /// The channel's name, or `dm`.
    #[serde(default)]
    pub channel: Option<String>,
    /// The config version the token was issued for: the run uses exactly that one.
    #[serde(default)]
    pub config_version: Option<u64>,
    #[serde(default)]
    pub run_id: Option<String>,
    /// The thread so far (ADR 0011), read from Mattermost by the service.
    #[serde(default)]
    pub thread: coworker_core::thread::Thread,
}

impl Grant {
    /// The config version as the store keys it; a number that doesn't fit is no version at all.
    pub fn config_version(&self) -> Option<u32> {
        self.config_version.and_then(|v| u32::try_from(v).ok())
    }
}

/// Why there is no grant.
#[derive(Debug, PartialEq, Eq)]
pub enum Denied {
    /// The service refused the worker pool's login: drop the cached Keycloak token, try later.
    LoginRejected(String),
    /// The service, or the worker's login, is down or refused for now: try the job later.
    Unavailable(String),
    /// The post may not be answered (403, with the reason to post), or is gone / already
    /// answered (404, 409: nothing to post).
    Refused(Option<String>),
    /// Anything else, a malformed reply included: counts as a failed try.
    Failed(String),
}

/// Asks for a run token. `worker_login` is the pool's Keycloak token (ADR 0010).
pub async fn request(
    http: &reqwest::Client,
    gateway_url: &str,
    worker_login: &str,
    post_id: &str,
    coworker: &str,
    job_id: &str,
) -> Result<Grant, Denied> {
    let resp = http
        .post(format!("{gateway_url}/tokens"))
        .bearer_auth(worker_login)
        .header("traceparent", current_traceparent().unwrap_or_default())
        .json(&serde_json::json!({ "post_id": post_id, "coworker": coworker, "job_id": job_id }))
        .send()
        .await
        .map_err(|e| Denied::Unavailable(format!("token service unreachable: {e}")))?;
    let code = resp.status().as_u16();
    let body = resp.text().await.unwrap_or_default();
    decide(code, &body)
}

/// The grant, or why not, from the service's status code and body.
pub fn decide(code: u16, body: &str) -> Result<Grant, Denied> {
    let error = || {
        serde_json::from_str::<serde_json::Value>(body)
            .ok()
            .and_then(|v| v["error"].as_str().map(str::to_string))
            .unwrap_or_else(|| "unknown".into())
    };
    match code {
        200 => {}
        // The worker's Keycloak token was refused: the caller drops it so the retry logs in again.
        401 => {
            return Err(Denied::LoginRejected(format!(
                "token service refused the worker login: {}",
                error()
            )));
        }
        403 => {
            return Err(Denied::Refused(Some(format!(
                "I can't help with this one: {}.",
                error()
            ))));
        }
        404 | 409 => return Err(Denied::Refused(None)),
        c if c >= 500 => {
            return Err(Denied::Unavailable(format!(
                "token service: {c} {}",
                error()
            )));
        }
        c => return Err(Denied::Failed(format!("token service: {c} {}", error()))),
    }
    let grant: Grant = serde_json::from_str(body)
        .map_err(|e| Denied::Failed(format!("token service reply is malformed: {e}")))?;
    if grant.token.trim().is_empty() || grant.question.trim().is_empty() {
        return Err(Denied::Failed(
            "token service reply has an empty token or question".into(),
        ));
    }
    Ok(grant)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_complete_reply_is_a_grant() {
        let g = decide(200, r#"{"token":"t","question":"who owns billing?","requester":"lee.kowalski","channel":"eng-all","config_version":4,"run_id":"r1","thread":{"posts":[],"left_out":0}}"#).unwrap();
        assert_eq!(
            (g.token.as_str(), g.requester.as_deref(), g.config_version()),
            ("t", Some("lee.kowalski"), Some(4))
        );
    }

    #[test]
    fn a_malformed_or_empty_reply_is_a_failure_not_a_blank_run() {
        assert!(matches!(decide(200, "not json"), Err(Denied::Failed(_))));
        assert!(
            matches!(decide(200, r#"{"question":"q"}"#), Err(Denied::Failed(_))),
            "no token"
        );
        assert!(matches!(
            decide(200, r#"{"token":"","question":"q"}"#),
            Err(Denied::Failed(_))
        ));
        assert!(matches!(
            decide(200, r#"{"token":"t","question":"  "}"#),
            Err(Denied::Failed(_))
        ));
        let huge = decide(
            200,
            r#"{"token":"t","question":"q","config_version":99999999999}"#,
        )
        .unwrap();
        assert_eq!(
            huge.config_version(),
            None,
            "a version that doesn't fit is not truncated"
        );
    }

    #[test]
    fn status_codes_map_to_what_the_job_does() {
        assert!(matches!(
            decide(401, r#"{"error":"expired"}"#),
            Err(Denied::LoginRejected(_))
        ));
        assert_eq!(
            decide(403, r#"{"error":"the channel is off limits"}"#).unwrap_err(),
            Denied::Refused(Some(
                "I can't help with this one: the channel is off limits.".into()
            ))
        );
        assert_eq!(decide(409, "").unwrap_err(), Denied::Refused(None));
        assert!(matches!(decide(503, ""), Err(Denied::Unavailable(_))));
        assert!(matches!(
            decide(400, r#"{"error":"bad"}"#),
            Err(Denied::Failed(_))
        ));
    }
}
