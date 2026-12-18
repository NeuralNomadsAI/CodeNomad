//! The OpenCode daemon: the shared connection (`opencode-service.ts`) found or started through
//! its CLI (`daemon`, `launch`) and admitted (`admission`), bounded native reads and the workspace
//! relay (`proxy`) with its session-list scope (`scope`), the executable's update status (`update`).
mod acquire;
pub mod admission;
mod connection;
#[cfg(test)]
mod connection_tests;
mod controls;
pub mod daemon;
pub mod install;
pub mod launch;
pub(crate) mod login_start;
mod logs;
mod prompt;
pub mod proxy;
pub(crate) mod proxy_body;
mod proxy_write;
pub mod scope;
pub mod service_action;
mod session_environment;
mod session_records;
pub mod update;

use std::time::Duration;

use axum::{
    Router,
    http::StatusCode as Status,
    routing::{any, get, post},
};
use serde_json::Value;
use tokio::time::Instant;

pub use admission::Refusal;
#[cfg(test)]
pub(crate) use connection::is_stale_reused_socket_error;
pub use connection::{ConnectionGuard, Native, adopt_configured_binary};
pub(crate) use connection::{is_connect_transport_error, send_idempotent_with_retry};
pub use daemon::Endpoint;
pub(crate) use session_records::{
    SessionLocationError, probe_session_record, session_location_before, session_location_checked,
    session_record_before,
};
pub use session_records::{
    session_location_at, session_record, session_record_at, session_record_list_at, session_record_media_at,
    session_record_media_raw_at, session_record_opaque_at, session_record_with_timeout, session_record_with_timeout_at,
};

pub(crate) use crate::opencode_wire::{GlobalConfigError, proof_read, read_bytes};
pub use crate::opencode_wire::{pre_dispatch_unavailable, read_json, upstream_error, valid_id};
use crate::{App, Error, Shared};

/// A working connection is rediscovered after this interval; only a different daemon replaces it.
const RECHECK: Duration = Duration::from_secs(30);
/// Strictly shorter than OpenCode's 4 s HTTP keep-alive timeout so reqwest proactively closes
/// idle pooled sockets before the daemon closes them.
pub(crate) const POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(2);
/// Idle pool timeout for OpenCode `>= 2.6.4` endpoints, whose HTTP keep-alive window is 60 s.
pub(crate) const POOL_IDLE_TIMEOUT_KEEPALIVE_60S: Duration = Duration::from_secs(30);
// Default headers/body inactivity limit of the reference's Undici transport.
const PROXY_IDLE: Duration = Duration::from_secs(300);

pub(crate) fn supports_long_keepalive(version: &str) -> bool {
    let trimmed = version.trim();
    let normalized = trimmed.strip_prefix('v').unwrap_or(trimmed);
    semver::Version::parse(normalized).is_ok_and(|parsed| parsed >= semver::Version::new(2, 6, 4))
}

#[cfg(test)]
pub(crate) fn pool_idle_timeout_for(version: &str) -> Duration {
    if supports_long_keepalive(version) { POOL_IDLE_TIMEOUT_KEEPALIVE_60S } else { POOL_IDLE_TIMEOUT }
}

/// Fastify 5 request body reading: rejects unsupported media types (`415`) before checking the
/// 1 MiB body limit (`413 FST_ERR_CTP_BODY_TOO_LARGE`). Briefly drains rejected bodies without
/// retaining them so HTTP/1.1 peers receive the 415/413 cleanly instead of a socket reset.
pub(crate) async fn read_fastify_body(
    request: axum::extract::Request,
) -> Result<Option<crate::shared::fastify::Body>, Error> {
    use crate::shared::fastify;
    use futures_util::StreamExt;
    const LIMIT: usize = 1024 * 1024;
    const DRAIN_LIMIT: usize = LIMIT + 64 * 1024;
    const DRAIN_TIME: Duration = Duration::from_secs(2);

    let media =
        || fastify::error(Status::UNSUPPORTED_MEDIA_TYPE, "FST_ERR_CTP_INVALID_MEDIA_TYPE", "Unsupported Media Type");
    let drain = |mut stream: axum::body::BodyDataStream, mut seen: usize| async move {
        let end = Instant::now() + DRAIN_TIME;
        while seen <= DRAIN_LIMIT {
            match tokio::time::timeout_at(end, stream.next()).await {
                Ok(Some(Ok(chunk))) => seen = seen.saturating_add(chunk.len()),
                _ => break,
            }
        }
    };
    let (head, body) = request.into_parts();
    let declared = head
        .headers
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<usize>().ok());
    match head.headers.get(axum::http::header::CONTENT_TYPE) {
        Some(kind) => {
            let essence = kind.to_str().unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
            if !matches!(essence.as_str(), "application/json" | "text/plain") {
                drain(body.into_data_stream(), 0).await;
                return Err(media());
            }
            let bytes = proxy_body::read(body, LIMIT, declared).await?;
            fastify::body(&head.headers, &bytes)
        }
        None => {
            // Fastify 5 rejects framed bodies (`Transfer-Encoding` or non-zero `Content-Length`)
            // without a supported `Content-Type`, even when a chunked stream carries zero bytes.
            let has_transfer_encoding = head.headers.contains_key(axum::http::header::TRANSFER_ENCODING);
            let non_zero_length = head
                .headers
                .get(axum::http::header::CONTENT_LENGTH)
                .is_some_and(|v| v.to_str().ok().map(str::trim) != Some("0"));
            if has_transfer_encoding || non_zero_length {
                drain(body.into_data_stream(), 0).await;
                return Err(media());
            }
            let mut stream = body.into_data_stream();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|_| media())?;
                if !chunk.is_empty() {
                    drain(stream, chunk.len()).await;
                    return Err(media());
                }
            }
            Ok(None)
        }
    }
}

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/workspaces/{id}/background-shells", get(proxy::shells::workspace_inventory))
        .route("/workspaces/{id}/instance", any(proxy::relay))
        .route("/workspaces/{id}/instance/{*route}", any(proxy::relay))
        .route("/api/opencode/service", post(service_action::handle))
        .route("/api/opencode/update", get(update::status))
        .route("/api/opencode/login-start", get(login_start::read).post(login_start::set))
        .route("/api/opencode/logs", get(logs::read))
        .route("/api/storage/binaries/validate", post(update::validate))
}

/// Marks a relayed native body whose content type must stay untouched.
#[derive(Clone)]
pub struct NativeBody;

/// `session-access-contract.ts` of the reference.
pub const SESSION_LOCATED_ELSEWHERE: &str = "session_located_elsewhere";
pub const SESSION_PLACEMENT_HEADER: &str = "x-codenomad-session-placement";

pub fn native_rpc_absent(body: &Value, status: Status) -> bool {
    status == Status::BAD_REQUEST
        && body.as_object().is_some_and(|o| o.len() == 3)
        && body["_tag"] == "RpcError"
        && matches!(body["type"].as_str(), Some("rpc.method_not_found" | "rpc.unavailable"))
        && body["message"].as_str().is_some_and(|s| !s.is_empty() && s.len() <= 4096)
}

/// The first directory in the native configuration catalogue is the daemon's global discovery root.
pub(crate) async fn global_config_directory(app: &App, endpoint: &Endpoint) -> Result<String, GlobalConfigError> {
    crate::opencode_wire::global_config_directory(app.native.client_for(endpoint), endpoint).await
}

#[cfg(test)]
mod service_tests;

#[cfg(test)]
mod regression_daemon;
