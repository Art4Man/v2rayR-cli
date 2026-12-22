//! Tells whether the connection really works, not just whether the core is running.

use crate::core::session::SessionInfo;
use crate::models::app_config::PingConfig;
use crate::services::speed_test;
use anyhow::{Context, Result};

/// Sends a request through the connection. Returns the delay in ms, or `None` when a
/// request would say nothing: in direct mode, or with a raw config of unknown ports.
pub async fn check(session: &SessionInfo, ping: &PingConfig) -> Result<Option<u32>> {
    let Some(port) = session.socks_port.filter(|_| session.can_check) else {
        return Ok(None);
    };
    speed_test::http_ping(port, ping.effective_url(), ping.http_ping_timeout_secs)
        .await
        .map(Some)
        .context("The server does not answer")
}
