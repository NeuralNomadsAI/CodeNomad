//! Native read-only SQLite outline reader for `POST /api/workspaces/:id/session-history/outline`.
//! Uses Variant B (single read transaction + streaming `serde_json` projection) and falls back
//! silently to the bundled plugin on any binding doubt, unknown schema, SQLite busy/I/O error or
//! unexpected row shape.
pub(crate) mod binding;
pub(crate) mod layout;
pub(crate) mod parse;
pub(crate) mod parse_fields;
pub(crate) mod project;
pub(crate) mod storage;
#[cfg(test)]
mod tests;

pub(super) use layout::LayoutMode;

use binding::{
    BindingCache, EndpointKey, FileIdentity, MESSAGE_HEAD_PREFIX_BYTES, MessageHeadWitness, SessionWitness,
    channel_from_version, check_after_updated, database_path_from_env, is_loopback_url, parse_message_head_prefix,
    validate_local_regular_file, verify_message_head, verify_session_row,
};
use bytes::Bytes;
use layout::{Cursor, KnownCheckpoint, OutlineRequest, OutlineResult};
use project::{ReadError, read_outline_in_tx};
use serde_json::Value;
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use storage::{StorageError, detect_split_storage, open_readonly, verify_base_schema};
use tokio::{sync::OwnedSemaphorePermit, time::Instant};
use tokio_util::sync::CancellationToken;

const MAX_OUTLINE_BYTES: usize = 24 * 1024 * 1024;
const HEAD_WITNESS_TIMEOUT: Duration = Duration::from_secs(3);

pub(super) struct NativeTicket {
    endpoint_key: EndpointKey,
    canonical_path: PathBuf,
    file_id: FileIdentity,
    cold_bound: bool,
}

pub(super) enum NativeOutcome {
    Ready { payload: Bytes, db_time_updated: i64, ticket: NativeTicket, mem: Option<OwnedSemaphorePermit> },
    Cancelled { mem: Option<OwnedSemaphorePermit> },
    Fallback { mem: Option<OwnedSemaphorePermit> },
}

fn binding_cache() -> &'static Mutex<BindingCache> {
    static CACHE: OnceLock<Mutex<BindingCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(BindingCache::default()))
}

fn log_fallback_once(generation: u64, cause: &'static str) {
    static LOGGED: OnceLock<Mutex<(u64, HashSet<&'static str>)>> = OnceLock::new();
    let mut guard =
        LOGGED.get_or_init(|| Mutex::new((u64::MAX, HashSet::new()))).lock().unwrap_or_else(|e| e.into_inner());
    if guard.0 != generation {
        guard.0 = generation;
        guard.1.clear();
    }
    if guard.1.insert(cause) {
        crate::host::log_file::info("history.native", &format!("outline fallback cause={cause}"));
    }
}

fn json_i64(value: &Value) -> Option<i64> {
    if let Some(i) = value.as_i64() {
        return Some(i);
    }
    if let Some(u) = value.as_u64() {
        return i64::try_from(u).ok();
    }
    value.as_f64().filter(|f| f.is_finite() && f.fract() == 0.0).map(|f| f as i64)
}

fn parse_outline_request(input: &Value, mode: LayoutMode) -> Option<OutlineRequest> {
    let session_id = input.get("sessionID")?.as_str()?.to_owned();
    let cursor = match input.get("cursor") {
        None | Some(Value::Null) => None,
        Some(obj) => Some(Cursor { after: json_i64(obj.get("after")?)?, through: json_i64(obj.get("through")?)? }),
    };
    let start_after = match input.get("after") {
        None | Some(Value::Null) => -1,
        Some(v) => json_i64(v)?,
    };
    let mut known = Vec::new();
    if let Some(items) = input.get("known").and_then(Value::as_array) {
        known.reserve(items.len());
        for item in items {
            known.push(KnownCheckpoint {
                after: json_i64(item.get("after")?)?,
                through: json_i64(item.get("through")?)?,
                digest: item.get("digest")?.as_str()?.to_owned(),
            });
        }
    }
    Some(OutlineRequest { session_id, cursor, start_after, known, mode })
}

pub(super) fn is_eligible(app: &crate::App, placement: &super::Placement) -> bool {
    if !app.native.current(&placement.endpoint) {
        return false;
    }
    let generation = app.native.generation();
    let check = || -> Result<(), &'static str> {
        if placement.endpoint.pid == 0 || !is_loopback_url(&placement.endpoint.url) {
            return Err("non_local_or_unattested_endpoint");
        }
        let Some(binary) = app.native.binary() else {
            return Err("no_local_daemon_lifecycle");
        };
        if crate::opencode::launch::wsl(&binary) {
            return Err("wsl_daemon");
        }
        if channel_from_version(&placement.endpoint.version).is_none() {
            return Err("unknown_channel");
        }
        Ok(())
    };
    match check() {
        Ok(()) => true,
        Err(cause) => {
            log_fallback_once(generation, cause);
            false
        }
    }
}

async fn resolve_candidate_path(
    app: &crate::App,
    endpoint: &crate::opencode::Endpoint,
) -> Result<(PathBuf, FileIdentity), &'static str> {
    let Some(channel) = channel_from_version(&endpoint.version) else {
        return Err("unknown_channel");
    };
    let isolated = crate::bench::isolated_opencode();
    let config_path = app.native.config_path();
    tokio::task::spawn_blocking(move || {
        let env = if isolated {
            std::env::vars().collect()
        } else {
            crate::opencode::launch::daemon_environment_from_config(config_path.as_deref())
                .map_err(|_| "daemon_env_unavailable")?
        };
        let candidate = database_path_from_env(&env, &channel).ok_or("candidate_path_unavailable")?;
        validate_local_regular_file(&candidate).ok_or("candidate_not_local_regular_file")
    })
    .await
    .map_err(|_| "candidate_resolve_join")?
}

async fn fetch_message_head(
    app: &crate::App,
    endpoint: &crate::opencode::Endpoint,
    session_id: &str,
    deadline: Instant,
) -> Option<MessageHeadWitness> {
    let mut url = endpoint.url.clone();
    url.path_segments_mut().ok()?.clear().extend(["api", "session", session_id, "message"]);
    url.query_pairs_mut().append_pair("limit", "1").append_pair("order", "desc");

    let left = deadline.saturating_duration_since(Instant::now());
    let timeout = left.min(HEAD_WITNESS_TIMEOUT);
    if timeout.is_zero() {
        return None;
    }
    let mut response = app
        .native
        .client_for(endpoint)
        .get(url)
        .basic_auth("opencode", Some(&endpoint.password))
        .timeout(timeout)
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let mut buf = Vec::with_capacity(4096);
    let mut complete = true;
    let read_deadline = Instant::now() + timeout;
    loop {
        let step_left = read_deadline.saturating_duration_since(Instant::now());
        if step_left.is_zero() {
            return None;
        }
        match tokio::time::timeout(step_left, response.chunk()).await {
            Ok(Ok(Some(chunk))) => {
                let room = MESSAGE_HEAD_PREFIX_BYTES.saturating_sub(buf.len());
                if chunk.len() <= room {
                    buf.extend_from_slice(&chunk);
                } else {
                    buf.extend_from_slice(&chunk[..room]);
                    complete = false;
                    break;
                }
            }
            Ok(Ok(None)) => break,
            _ => return None,
        }
    }
    parse_message_head_prefix(&buf, complete)
}

/// Drops/cancels a running SQLite statement via `rusqlite::InterruptHandle` if the request future
/// is dropped (client disconnect, timeout, or daemon retirement).
struct InterruptGuard {
    cancel: CancellationToken,
    handle: Arc<Mutex<Option<rusqlite::InterruptHandle>>>,
}

impl Drop for InterruptGuard {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Ok(guard) = self.handle.lock()
            && let Some(h) = guard.as_ref()
        {
            h.interrupt();
        }
    }
}

/// Attempts a native read-only SQLite outline scan for `outline` requests.
/// Always returns the caller's `mem` permit so ownership stays bounded across fallback or drop.
#[allow(clippy::too_many_arguments)]
pub(super) async fn try_outline(
    app: &crate::App,
    session_id: &str,
    placement: &super::Placement,
    input: &Value,
    mode: LayoutMode,
    deadline: Instant,
    mem: Option<OwnedSemaphorePermit>,
) -> NativeOutcome {
    let generation = app.native.generation();
    if !app.native.current(&placement.endpoint) {
        return NativeOutcome::Fallback { mem };
    }
    let Some(req) = parse_outline_request(input, mode) else {
        log_fallback_once(generation, "invalid_outline_input");
        return NativeOutcome::Fallback { mem };
    };
    let Some(witness) = SessionWitness::from_placement_source(placement.source()) else {
        log_fallback_once(generation, "missing_session_witness");
        return NativeOutcome::Fallback { mem };
    };
    if witness.id != session_id {
        log_fallback_once(generation, "session_id_mismatch");
        return NativeOutcome::Fallback { mem };
    }
    let (canonical_path, file_id) = match resolve_candidate_path(app, &placement.endpoint).await {
        Ok(found) => found,
        Err(cause) => {
            log_fallback_once(generation, cause);
            return NativeOutcome::Fallback { mem };
        }
    };
    let endpoint_key = EndpointKey {
        url: placement.endpoint.url.as_str().to_owned(),
        pid: placement.endpoint.pid,
        version: placement.endpoint.version.clone(),
        generation,
    };
    let cached =
        binding_cache().lock().unwrap_or_else(|e| e.into_inner()).contains(&endpoint_key, &canonical_path, &file_id);

    let head_witness = if cached {
        None
    } else {
        match fetch_message_head(app, &placement.endpoint, session_id, deadline).await {
            Some(head) => Some(head),
            None => {
                log_fallback_once(generation, "head_witness_unavailable");
                return NativeOutcome::Fallback { mem };
            }
        }
    };

    let cancel = CancellationToken::new();
    let interrupt_slot = Arc::new(Mutex::new(None::<rusqlite::InterruptHandle>));
    let guard = InterruptGuard { cancel: cancel.clone(), handle: interrupt_slot.clone() };
    let path_for_worker = canonical_path.clone();
    let expected_file_id = file_id.clone();

    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn_blocking(move || {
        let result = run_blocking_outline(
            &path_for_worker,
            &expected_file_id,
            &witness,
            head_witness.as_ref(),
            &req,
            &cancel,
            &interrupt_slot,
        );
        (result, mem)
    });

    let joined = tasks.join_next().await;
    drop(guard);

    let Some(Ok((outcome, mem))) = joined else {
        log_fallback_once(generation, "worker_join_failed");
        return NativeOutcome::Fallback { mem: None };
    };

    match outcome {
        Ok((payload, db_time_updated)) => NativeOutcome::Ready {
            payload,
            db_time_updated,
            ticket: NativeTicket { endpoint_key, canonical_path, file_id, cold_bound: !cached },
            mem,
        },
        Err(BlockingError::Cancelled) => NativeOutcome::Cancelled { mem },
        Err(BlockingError::Fallback(cause)) => {
            binding_cache().lock().unwrap_or_else(|e| e.into_inner()).invalidate(&endpoint_key, &canonical_path);
            log_fallback_once(generation, cause);
            NativeOutcome::Fallback { mem }
        }
    }
}

/// Validates the post-read session timestamp bracket against `placement.latest()` and commits
/// a cold binding to the cache only once the upper bound passes.
pub(super) fn confirm_after_read(
    generation: u64,
    ticket: &NativeTicket,
    db_time_updated: i64,
    newest_session: &Value,
) -> bool {
    if !check_after_updated(db_time_updated, newest_session) {
        binding_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .invalidate(&ticket.endpoint_key, &ticket.canonical_path);
        log_fallback_once(generation, "session_after_bound_mismatch");
        return false;
    }
    if ticket.cold_bound {
        binding_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(
            ticket.endpoint_key.clone(),
            ticket.canonical_path.clone(),
            ticket.file_id.clone(),
        );
    }
    true
}

enum BlockingError {
    Cancelled,
    Fallback(&'static str),
}

fn run_blocking_outline(
    path: &std::path::Path,
    expected_file_id: &FileIdentity,
    witness: &SessionWitness,
    head_witness: Option<&MessageHeadWitness>,
    req: &OutlineRequest,
    cancel: &CancellationToken,
    interrupt_slot: &Arc<Mutex<Option<rusqlite::InterruptHandle>>>,
) -> Result<(Bytes, i64), BlockingError> {
    if cancel.is_cancelled() {
        return Err(BlockingError::Cancelled);
    }
    let conn = open_readonly(path).map_err(|_| BlockingError::Fallback("sqlite_open_error"))?;
    let current_id = FileIdentity::read(path).map_err(|_| BlockingError::Fallback("file_identity_post_open"))?;
    if &current_id != expected_file_id {
        return Err(BlockingError::Fallback("file_identity_changed"));
    }

    let handle = conn.get_interrupt_handle();
    if let Ok(mut slot) = interrupt_slot.lock() {
        *slot = Some(handle);
    }
    struct ClearInterrupt<'a>(&'a Arc<Mutex<Option<rusqlite::InterruptHandle>>>);
    impl Drop for ClearInterrupt<'_> {
        fn drop(&mut self) {
            if let Ok(mut slot) = self.0.lock() {
                *slot = None;
            }
        }
    }
    let _clear = ClearInterrupt(interrupt_slot);
    if cancel.is_cancelled() {
        return Err(BlockingError::Cancelled);
    }

    conn.execute_batch("BEGIN").map_err(|_| {
        if cancel.is_cancelled() { BlockingError::Cancelled } else { BlockingError::Fallback("sqlite_begin_error") }
    })?;
    let tx_res = run_in_tx(&conn, witness, head_witness, req, &|| cancel.is_cancelled());
    let _ = conn.execute_batch("ROLLBACK");
    tx_res
}

fn run_in_tx(
    conn: &rusqlite::Connection,
    witness: &SessionWitness,
    head_witness: Option<&MessageHeadWitness>,
    req: &OutlineRequest,
    cancelled: &dyn Fn() -> bool,
) -> Result<(Bytes, i64), BlockingError> {
    verify_base_schema(conn).map_err(|e| match e {
        StorageError::Unsupported => BlockingError::Fallback("unexpected_base_schema"),
        StorageError::Fallback(cause) => BlockingError::Fallback(cause),
    })?;

    let (boundary, db_time_updated) = verify_session_row(conn, witness).map_err(BlockingError::Fallback)?;
    if let Some(head) = head_witness {
        verify_message_head(conn, &req.session_id, head).map_err(BlockingError::Fallback)?;
    }

    let split = match detect_split_storage(conn) {
        Ok(s) => s,
        Err(StorageError::Unsupported) => {
            let bytes = serde_json::to_vec(&OutlineResult::Blocked { reason: "unsupported_storage" })
                .map_err(|_| BlockingError::Fallback("serialize_error"))?;
            return Ok((Bytes::from(bytes), db_time_updated));
        }
        Err(StorageError::Fallback(cause)) => return Err(BlockingError::Fallback(cause)),
    };

    let result = match read_outline_in_tx(conn, req, boundary.as_deref(), split, cancelled) {
        Ok(res) => res,
        Err(ReadError::Cancelled) => return Err(BlockingError::Cancelled),
        Err(ReadError::Fallback(cause)) => return Err(BlockingError::Fallback(cause)),
    };
    if cancelled() {
        return Err(BlockingError::Cancelled);
    }

    let bytes = serde_json::to_vec(&result).map_err(|_| BlockingError::Fallback("serialize_error"))?;
    if bytes.len() > MAX_OUTLINE_BYTES {
        return Err(BlockingError::Fallback("outline_exceeds_limit"));
    }
    Ok((Bytes::from(bytes), db_time_updated))
}
