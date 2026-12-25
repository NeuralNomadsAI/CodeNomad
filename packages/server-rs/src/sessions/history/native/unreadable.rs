//! Why this daemon's database can never be read, for a history answer it cannot give.
use super::{
    BlockingError, InterruptGuard,
    binding::EndpointKey,
    binding_cache, in_snapshot, resolve_or_cached_candidate,
    storage::{StorageError, verify_base_schema},
};
use std::sync::Arc;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// `None` for anything that may pass by itself: a slow or busy database, a proof still running.
pub(crate) async fn unreadable(
    app: &crate::App,
    endpoint: &Arc<crate::opencode::Endpoint>,
    deadline: Instant,
) -> Option<&'static str> {
    let key = EndpointKey {
        url: endpoint.url.as_str().to_owned(),
        pid: endpoint.pid,
        version: endpoint.version.clone(),
        generation: app.native.generation(),
    };
    let (path, _, file_id) = match resolve_or_cached_candidate(app, endpoint, &key, None, || {}).await {
        Ok(found) => found,
        Err(fallback) => return cause(fallback),
    };
    // Only a database already proven is read. A proof still missing may yet come: the read that
    // waited for it was the wait.
    if !binding_cache().lock().unwrap_or_else(|e| e.into_inner()).contains(&key, &path, &file_id) {
        return None;
    }
    let (native, daemon) = (app.native.clone(), Arc::clone(endpoint));
    let cancel = CancellationToken::new();
    let interrupt = Arc::default();
    let _guard = InterruptGuard { cancel: cancel.clone(), handle: Arc::clone(&interrupt) };
    let schema = tokio::task::spawn_blocking(move || {
        in_snapshot(&native, &daemon, &path, &file_id, &cancel, &interrupt, |conn| {
            verify_base_schema(conn).map_err(|error| match error {
                StorageError::Fallback(cause) => BlockingError::Fallback(cause),
                StorageError::Unsupported => BlockingError::Fallback("unexpected_base_schema"),
            })
        })
    });
    match tokio::time::timeout_at(deadline, schema).await {
        Ok(Ok(Err(BlockingError::Fallback(fallback)))) => cause(fallback),
        _ => None,
    }
}

/// The `cause` a client is told for a fallback of the reader that cannot pass by itself.
fn cause(fallback: &str) -> Option<&'static str> {
    match fallback {
        "non_local_or_unattested_endpoint" | "no_local_daemon_lifecycle" | "wsl_daemon"
        // The database is named elsewhere than on a local disk.
        | "candidate_path_unavailable" | "candidate_not_local_regular_file" => Some("other_system"),
        "unknown_channel" | "unknown_session_schema" | "unknown_message_schema" | "unexpected_base_schema" => {
            Some("unsupported_opencode")
        }
        _ => None,
    }
}
