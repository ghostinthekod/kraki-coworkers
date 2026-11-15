//! Reading environment variables, for each service's settings module (the only place a service
//! reads them, ADR 0018). Core itself takes its settings as parameters.

/// A variable that is set and not empty.
pub fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// A variable the service can't start without.
pub fn required(name: &str) -> anyhow::Result<String> {
    var(name).ok_or_else(|| anyhow::anyhow!("{name} is required (cargo xtask bootstrap)"))
}

/// A base URL without a trailing slash.
pub fn url(name: &str, default: &str) -> String {
    var(name).unwrap_or_else(|| default.into()).trim_end_matches('/').to_string()
}

/// What every service reads the same way: NATS, the worker pool's size, logs and traces.
#[derive(Clone, Debug)]
pub struct Platform {
    /// NATS_URL; None: no NATS (the gateway and the API then run without the queue).
    pub nats_url: Option<String>,
    /// MAX_RUNS_IN_FLIGHT: jobs the worker pool takes at once (the workers' consumer).
    pub max_runs_in_flight: i64,
    pub telemetry: crate::telemetry::Settings,
}

impl Platform {
    /// `service` names the service in traces unless OTEL_SERVICE_NAME does.
    pub fn read(service: &str) -> anyhow::Result<Self> {
        Ok(Platform {
            nats_url: var("NATS_URL"),
            max_runs_in_flight: var("MAX_RUNS_IN_FLIGHT").map(|v| v.parse()).transpose().map_err(|e| anyhow::anyhow!("MAX_RUNS_IN_FLIGHT: {e}"))?.unwrap_or(8),
            telemetry: crate::telemetry::Settings {
                service_name: var("OTEL_SERVICE_NAME").unwrap_or_else(|| service.to_string()),
                otlp_endpoint: var("OTEL_EXPORTER_OTLP_ENDPOINT"),
                log_filter: var("RUST_LOG").unwrap_or_else(|| "info".into()),
                capture_content: var("OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT").is_some_and(|v| v.eq_ignore_ascii_case("true")),
            },
        })
    }

    /// The NATS URL; the compose default when NATS_URL is unset.
    pub fn nats_url(&self) -> &str {
        self.nats_url.as_deref().unwrap_or("nats://nats:4222")
    }
}
