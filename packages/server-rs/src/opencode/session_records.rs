//! Bounded native session record and session location reads.
use std::{sync::Arc, time::Duration};

use axum::http::StatusCode as Status;
use serde_json::Value;

use super::{Endpoint, Native, proof_read::ProofReadBudget, upstream_error, valid_id};
use crate::{App, Error, error, opencode_wire::RecordLookupError};

pub async fn session_record(app: &App, id: &str) -> Result<Value, Error> {
    session_record_with_timeout(app, id, Duration::from_secs(4)).await
}

pub async fn session_record_with_timeout(app: &App, id: &str, timeout: Duration) -> Result<Value, Error> {
    let endpoint = app.native.endpoint().ok_or_else(|| upstream_error())?;
    session_record_with_timeout_at(app, &endpoint, id, timeout).await
}

pub async fn session_record_at(app: &App, endpoint: &Endpoint, id: &str) -> Result<Value, Error> {
    session_record_before(app, endpoint, id, &ProofReadBudget::new()).await
}

pub async fn session_record_with_timeout_at(
    app: &App,
    endpoint: &Endpoint,
    id: &str,
    timeout: Duration,
) -> Result<Value, Error> {
    session_record_before(app, endpoint, id, &ProofReadBudget::single(timeout)).await
}

pub(crate) async fn session_record_before(
    app: &App,
    endpoint: &Endpoint,
    id: &str,
    budget: &ProofReadBudget,
) -> Result<Value, Error> {
    if !valid_id(id) {
        return Err(error(Status::BAD_REQUEST, "Invalid session ID"));
    }
    session_record_segment_at(&app.native, endpoint, id, budget, true, 2 * 1024 * 1024, false).await
}

/// Desktop discovery treats an absent, replaced or temporarily unreachable daemon as a miss.
/// A probe must not publish a server fault for an HTTP error it never returns to the caller.
pub(crate) async fn probe_session_record(native: &Native, id: &str) -> Option<Value> {
    if !valid_id(id) {
        return None;
    }
    let endpoint = native.endpoint()?;
    let budget = ProofReadBudget::single(Duration::from_secs(4));
    let record = crate::diagnostics::suppress(session_record_segment_at(
        native,
        &endpoint,
        id,
        &budget,
        true,
        2 * 1024 * 1024,
        false,
    ));
    tokio::select! {
        biased;
        _ = native.wait_retired(&endpoint) => None,
        result = record => result.ok().filter(|_| native.current(&endpoint)),
    }
}

/// Variant for opaque session IDs (`navigation-contract.ts` / `session-media-contract.ts`)
/// with caller-selected timeout, strict ID enforcement, and body size cap.
pub async fn session_record_opaque_at(
    app: &App,
    endpoint: &Endpoint,
    id: &str,
    timeout: Duration,
    strict_id: bool,
    max_bytes: usize,
) -> Result<Value, Error> {
    if id.is_empty()
        || id.encode_utf16().nth(256).is_some()
        || matches!(id, "." | "..")
        || id.bytes().any(|b| b.is_ascii_control())
    {
        return Err(error(Status::BAD_REQUEST, "Invalid session ID"));
    }
    session_record_segment_at(&app.native, endpoint, id, &ProofReadBudget::single(timeout), strict_id, max_bytes, true)
        .await
}

/// Variant for `GET /api/session/:id/message` admission checks: accepts opaque session IDs with
/// the 30 s budget and uniform 16 MiB session-record cap matching history/media reads.
pub async fn session_record_list_at(app: &App, endpoint: &Endpoint, id: &str) -> Result<Value, Error> {
    session_record_opaque_at(app, endpoint, id, Duration::from_secs(30), true, 16 * 1024 * 1024).await
}

/// Variant for opaque media/history-media session IDs (TS `session-media-contract.ts`).
/// Uses the full 30 s route budget and 16 MiB body cap (TS `session-media-fetch.ts:29-46`).
pub async fn session_record_media_at(app: &App, endpoint: &Endpoint, id: &str) -> Result<Value, Error> {
    session_record_opaque_at(app, endpoint, id, Duration::from_secs(30), true, 16 * 1024 * 1024).await
}

/// Variant for `session-media` that lets the caller classify an unexpected `data.id`
/// (`403` on initial lookup, `409` on revalidation, matching TS `session-media.ts:54-70`).
pub async fn session_record_media_raw_at(app: &App, endpoint: &Endpoint, id: &str) -> Result<Value, Error> {
    session_record_opaque_at(app, endpoint, id, Duration::from_secs(30), false, 16 * 1024 * 1024).await
}

pub(crate) enum SessionLocationError {
    NotFound,
    Unattempted,
    LookupFailed,
}

async fn session_record_segment_at(
    native: &Native,
    endpoint: &Endpoint,
    id: &str,
    budget: &ProofReadBudget,
    strict_id: bool,
    max_bytes: usize,
    compact: bool,
) -> Result<Value, Error> {
    match session_record_segment_checked(native, endpoint, id, budget, strict_id, max_bytes, compact).await {
        Ok(record) => Ok(record),
        Err(RecordLookupError::BudgetSpent) => Err(upstream_error()),
        Err(RecordLookupError::Error(err)) => Err(err),
    }
}

async fn session_record_segment_checked(
    native: &Native,
    endpoint: &Endpoint,
    id: &str,
    budget: &ProofReadBudget,
    strict_id: bool,
    max_bytes: usize,
    compact: bool,
) -> Result<Value, RecordLookupError> {
    let (raw, parse_permit) = crate::opencode_wire::fetch_session_record_raw(
        native.client_for(endpoint),
        endpoint,
        id,
        budget,
        max_bytes,
        compact,
    )
    .await?;
    if !compact {
        return crate::opencode_wire::parse_full_session_record(raw, id, strict_id, budget, parse_permit).await;
    }
    if raw.len() > 32 * 1024 {
        let expected = id.to_owned();
        // Move `parse_permit` into `spawn_blocking` so cancelling the request never releases the
        // slot while the worker still holds the raw JSON buffer or parsed tree.
        tokio::time::timeout_at(
            budget.deadline,
            tokio::task::spawn_blocking(move || {
                let _permit = parse_permit;
                crate::opencode_wire::extract_session_record(&raw, &expected, strict_id)
            }),
        )
        .await
        .map_err(|_| RecordLookupError::Error(upstream_error()))?
        .map_err(|_| RecordLookupError::Error(upstream_error()))?
        .map_err(|_| RecordLookupError::Error(upstream_error()))
    } else {
        crate::opencode_wire::extract_session_record(&raw, id, strict_id)
            .map_err(|_| RecordLookupError::Error(upstream_error()))
    }
}

/// Returns `Ok(Some(directory))` when the session belongs to a local directory with no
/// `workspaceID`, `Ok(None)` when the session carries a native `workspaceID` selector (foreign
/// workspace), and `Err` when the native record cannot be read.
pub async fn session_location_at(app: &App, endpoint: &Arc<Endpoint>, id: &str) -> Result<Option<String>, Error> {
    session_location_before(app, endpoint, id, &ProofReadBudget::single(Duration::from_secs(4))).await
}

pub(crate) async fn session_location_before(
    app: &App,
    endpoint: &Endpoint,
    id: &str,
    budget: &ProofReadBudget,
) -> Result<Option<String>, Error> {
    let record = session_record_before(app, endpoint, id, budget).await?;
    if record["location"].get("workspaceID").is_some() {
        return Ok(None);
    }
    record["location"]["directory"].as_str().map(|dir| Some(dir.to_owned())).ok_or_else(|| upstream_error())
}

/// Like `session_location_before`, distinguishing a read that could not be attempted because
/// `budget` was already exhausted from a dispatched lookup that failed or timed out.
pub(crate) async fn session_location_checked(
    app: &App,
    endpoint: &Endpoint,
    id: &str,
    budget: &ProofReadBudget,
) -> Result<Option<String>, SessionLocationError> {
    if !valid_id(id) {
        return Err(SessionLocationError::LookupFailed);
    }
    let record =
        match session_record_segment_checked(&app.native, endpoint, id, budget, true, 2 * 1024 * 1024, false).await {
            Ok(record) => record,
            Err(RecordLookupError::BudgetSpent) => return Err(SessionLocationError::Unattempted),
            Err(RecordLookupError::Error(err)) if err.0 == Status::NOT_FOUND => {
                return Err(SessionLocationError::NotFound);
            }
            Err(RecordLookupError::Error(_)) => return Err(SessionLocationError::LookupFailed),
        };
    if record["location"].get("workspaceID").is_some() {
        return Ok(None);
    }
    record["location"]["directory"].as_str().map(|dir| Some(dir.to_owned())).ok_or(SessionLocationError::LookupFailed)
}

pub async fn verify_mutation(app: &App, id: &str, directory: &str, record: &Value) -> Result<(), Error> {
    let endpoint = app.native.endpoint().ok_or_else(upstream_error)?;
    verify_mutation_at(app, &endpoint, id, directory, record).await
}

pub(crate) async fn verify_mutation_at(
    app: &App,
    endpoint: &Arc<Endpoint>,
    id: &str,
    directory: &str,
    record: &Value,
) -> Result<(), Error> {
    verify_ordinary_session_at(app, endpoint, id, directory, None, record).await
}

pub(crate) async fn verify_ordinary_session_at(
    app: &App,
    endpoint: &Arc<Endpoint>,
    id: &str,
    directory: &str,
    workspace_id: Option<&str>,
    record: &Value,
) -> Result<(), Error> {
    verify_ordinary_session_before(app, endpoint, id, directory, workspace_id, record, &ProofReadBudget::new()).await
}

pub(crate) async fn verify_ordinary_session_before(
    app: &App,
    endpoint: &Arc<Endpoint>,
    id: &str,
    directory: &str,
    workspace_id: Option<&str>,
    record: &Value,
    budget: &ProofReadBudget,
) -> Result<(), Error> {
    crate::opencode_wire::verify_ordinary_session_before(
        app.native.client_for(endpoint),
        endpoint,
        id,
        directory,
        workspace_id,
        record,
        budget,
    )
    .await
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::{Router, routing::get};
    use serde_json::json;

    use super::*;

    #[tokio::test]
    async fn a_failed_session_record_read_is_reported_where_it_failed() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let native = Native::test_connection(listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let counted = hits.clone();
        let upstream = Router::new().route(
            "/api/session/ses_broken",
            get(move || {
                counted.fetch_add(1, Ordering::Relaxed);
                async { Status::INTERNAL_SERVER_ERROR }
            }),
        );
        let server = tokio::spawn(async { axum::serve(listener, upstream).await.unwrap() });
        let endpoint = native.endpoint().unwrap();
        let capture = crate::diagnostics::TestCapture::new();
        capture
            .scope(async {
                assert!(probe_session_record(&native, "ses_broken").await.is_none());
                assert_eq!(capture.take(), Vec::<String>::new(), "a desktop probe records nothing");

                let budget = ProofReadBudget::new();
                let read = session_record_segment_at(&native, &endpoint, "ses_broken", &budget, true, 4096, false);
                assert_eq!(read.await.unwrap_err().0, Status::BAD_GATEWAY);
                let failed = capture.take();
                // What a call through a function pointer reports: the definition, not the failure.
                let pointer: fn() -> Error = upstream_error;
                let _ = pointer();
                let definition = capture.take();
                assert_eq!(failed.len(), 1, "{failed:?}");
                assert_eq!(definition.len(), 1, "{definition:?}");
                assert_ne!(failed, definition, "the diagnostic names the failing line");
                assert_eq!(hits.load(Ordering::Relaxed), 2, "both reads reached the native status check");
            })
            .await;
        server.abort();
    }

    #[tokio::test]
    async fn desktop_session_probe_recovers_after_absent_and_unavailable_endpoints() {
        let native = Native::test_connection("127.0.0.1:1".parse().unwrap());
        *native.inner.endpoint.write().unwrap() = None;
        assert!(probe_session_record(&native, "ses_relaunch").await.is_none());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        native.replace_test_endpoint(listener.local_addr().unwrap());
        let attempts = Arc::new(AtomicUsize::new(0));
        let upstream = {
            let attempts = attempts.clone();
            Router::new().route(
                "/api/session/ses_relaunch",
                get(move || {
                    let first = attempts.fetch_add(1, Ordering::Relaxed) == 0;
                    async move {
                        if first {
                            return (Status::SERVICE_UNAVAILABLE, axum::Json(Value::Null));
                        }
                        (
                            Status::OK,
                            axum::Json(json!({"data":{"id":"ses_relaunch","location":{"directory":"fixture"}}})),
                        )
                    }
                }),
            )
        };
        let server = tokio::spawn(async { axum::serve(listener, upstream).await.unwrap() });
        assert!(probe_session_record(&native, "ses_relaunch").await.is_none());
        assert_eq!(probe_session_record(&native, "ses_relaunch").await.unwrap()["location"]["directory"], "fixture");
        assert_eq!(attempts.load(Ordering::Relaxed), 2);
        server.abort();
    }
}
