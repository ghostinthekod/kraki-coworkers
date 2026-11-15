//! One active instance of a service (the connector, the auditor): it holds a lease in a NATS KV
//! bucket (15-second TTL, renewed every 5 seconds). Another instance waits as the standby until
//! the lease expires.

use crate::queue::async_nats::jetstream::kv::Store;
use std::time::Duration;

const KEY: &str = "active";
const RENEW_EVERY: Duration = Duration::from_secs(5);

/// Takes the lease (waiting while another instance holds it), then keeps renewing it in the
/// background. `service` names the service in the log.
pub async fn hold(lease: Store, service: &'static str) {
    let me = uuid::Uuid::new_v4().simple().to_string();
    let revision = take(&lease, &me, service).await;
    tracing::info!(instance = %me, "{service} active");
    tokio::spawn(renew(lease, me, revision, service));
}

async fn take(lease: &Store, me: &str, service: &str) -> u64 {
    loop {
        match lease.create(KEY, me.to_string().into()).await {
            Ok(revision) => return revision,
            Err(_) => {
                tracing::info!("another {service} is active; waiting as the standby");
                tokio::time::sleep(RENEW_EVERY).await;
            }
        }
    }
}

async fn renew(lease: Store, me: String, mut revision: u64, service: &str) {
    loop {
        tokio::time::sleep(RENEW_EVERY).await;
        match lease.update(KEY, me.clone().into(), revision).await {
            Ok(rev) => revision = rev,
            Err(e) => {
                // Someone else holds it now (we were paused too long): stop, so two never run.
                tracing::error!(error = %e, "lost the {service} lease; exiting");
                std::process::exit(1);
            }
        }
    }
}
