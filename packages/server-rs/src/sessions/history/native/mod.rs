//! Read-only SQLite history reader for `POST /api/workspaces/:id/session-history/`
//! (`outline`, `outlinePreview`, `window`), and the history searches ([`search`]), `sessionAttachment`
//! download, image gallery, media undo check and Images conversation ([`lookup`]). Opens a single
//! read-only transaction and gives no answer on any binding doubt, unknown schema, SQLite busy/I/O
//! error, size-limit ambiguity or unexpected shape.
pub(crate) mod binding;
mod cleanup;
mod gallery;
mod gallery_image;
mod js;
pub(crate) mod layout;
mod lookup;
pub(crate) mod media;
pub(crate) mod media_stream;
mod outline_cache;
#[cfg(test)]
mod outline_cache_tests;
pub(crate) mod parse;
pub(crate) mod parse_fields;
pub(crate) mod preview;
pub(crate) mod preview_parse;
mod preview_subagent;
#[cfg(test)]
mod preview_tests;
pub(crate) mod project;
mod proof;
pub(crate) mod search;
#[cfg(test)]
mod search_tool_tests;
pub(crate) mod storage;
#[cfg(test)]
mod tests;
mod unreadable;
pub(crate) mod user_files;
pub(crate) mod window;
mod window_assemble;
pub(crate) mod window_filter;
#[cfg(test)]
mod window_filter_tests;
#[cfg(test)]
mod window_media_tests;
mod window_project;
#[cfg(test)]
mod window_route_tests;
pub(crate) mod window_rows;
mod window_scan;
#[cfg(test)]
mod window_tests;
mod window_usage;
pub(crate) mod witness;

pub(crate) use cleanup::serve;
pub(super) use layout::LayoutMode;

use binding::{
    BindingCache, CachedCandidate, EndpointKey, FileIdentity, candidates, channel_from_version, is_lasting_fallback,
    is_loopback_url,
};
use layout::{Cursor, KnownCheckpoint, OutlineRequest, OutlineResult};
pub(crate) use lookup::SLOT_WAIT;
pub(super) use lookup::attachment;
pub(super) use lookup::fork_boundary;
pub(crate) use lookup::{images, images_conversation, media_visible};
use lookup::{proven, read_proven};
use preview::{OutlinePreviewRequest, OutlinePreviewResult, read_outline_previews_in_tx};
use project::{ReadError, read_outline_held};
use serde_json::Value;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};
use storage::{StorageError, detect_split_storage, open_readonly, verify_base_schema};
use tokio::{sync::OwnedSemaphorePermit, time::Instant};
use tokio_util::sync::CancellationToken;
pub(super) use unreadable::unreadable;
use window::{NavigationTarget, WindowPayload, WindowRequest, read_window_in_tx};
pub(super) use window_filter::WindowFilter;
use witness::{SessionWitness, check_after_updated, verify_session_row};

const MAX_OUTLINE_BYTES: usize = 24 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
pub(super) enum NativeRequestKind {
    Outline(LayoutMode),
    OutlinePreview,
    Window { reference_files: bool, filter: Option<WindowFilter> },
}

enum NativeRequest {
    Outline(OutlineRequest),
    OutlinePreview(OutlinePreviewRequest),
    Window(WindowRequest),
}

impl NativeRequest {
    fn label(&self) -> &'static str {
        match self {
            Self::Outline(_) => "outline",
            Self::OutlinePreview(_) => "outlinePreview",
            Self::Window(_) => "window",
        }
    }
}

impl NativeRequestKind {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Outline(_) => "outline",
            Self::OutlinePreview => "outlinePreview",
            Self::Window { .. } => "window",
        }
    }
}

pub(super) struct NativeTicket {
    endpoint_key: EndpointKey,
    canonical_path: PathBuf,
}

pub(super) struct NativePlan {
    endpoint_key: EndpointKey,
    canonical_path: PathBuf,
    blobs_dir: Option<PathBuf>,
    file_id: FileIdentity,
    witness: SessionWitness,
    req: NativeRequest,
}

pub(super) enum NativeOutcome {
    Ready { payload: Vec<u8>, db_time_updated: i64, ticket: NativeTicket, mem: Option<OwnedSemaphorePermit> },
    Cancelled { _mem: Option<OwnedSemaphorePermit> },
    Fallback { mem: Option<OwnedSemaphorePermit> },
}

fn binding_cache() -> &'static Mutex<BindingCache> {
    static CACHE: OnceLock<Mutex<BindingCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(BindingCache::default()))
}

pub(super) fn log_fallback_once(generation: u64, action: &'static str, cause: &'static str) {
    static LOGGED: OnceLock<Mutex<(u64, HashSet<(&'static str, &'static str)>)>> = OnceLock::new();
    let mut guard =
        LOGGED.get_or_init(|| Mutex::new((u64::MAX, HashSet::new()))).lock().unwrap_or_else(|e| e.into_inner());
    if guard.0 != generation {
        guard.0 = generation;
        guard.1.clear();
    }
    if guard.1.insert((action, cause)) {
        crate::host::log_file::info("history.native", &format!("{action} fallback cause={cause}"));
    }
}

fn record_fallback(endpoint_key: &EndpointKey, action: &'static str, cause: &'static str) {
    if is_lasting_fallback(cause) {
        binding_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_candidate(endpoint_key.clone(), CachedCandidate::LastingFallback(cause));
    }
    log_fallback_once(endpoint_key.generation, action, cause);
}

fn json_i64(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_u64().and_then(|u| i64::try_from(u).ok()))
        .or_else(|| value.as_f64().filter(|f| f.is_finite() && f.fract() == 0.0).map(|f| f as i64))
}

fn parse_outline_request(input: &Value, mode: LayoutMode) -> Option<OutlineRequest> {
    let session_id = input.get("sessionID")?.as_str()?.to_owned();
    let cursor = match input.get("cursor") {
        None | Some(Value::Null) => None,
        Some(o) => Some(Cursor { after: json_i64(o.get("after")?)?, through: json_i64(o.get("through")?)? }),
    };
    let start_after = match input.get("after") {
        None | Some(Value::Null) => -1,
        Some(v) => json_i64(v)?,
    };
    let known = match input.get("known") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|i| {
                Some(KnownCheckpoint {
                    after: json_i64(i.get("after")?)?,
                    through: json_i64(i.get("through")?)?,
                    digest: i.get("digest")?.as_str()?.to_owned(),
                })
            })
            .collect::<Option<Vec<_>>>()?,
        Some(_) => return None,
    };
    Some(OutlineRequest { session_id, cursor, start_after, known, mode })
}

fn parse_preview_request(input: &Value) -> Option<OutlinePreviewRequest> {
    let session_id = input.get("sessionID")?.as_str()?.to_owned();
    let message_ids = input
        .get("messageIDs")?
        .as_array()?
        .iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()?;
    if message_ids.is_empty() || message_ids.len() > 12 {
        return None;
    }
    Some(OutlinePreviewRequest { session_id, message_ids })
}

fn parse_window_request(input: &Value, reference_files: bool, filter: Option<WindowFilter>) -> Option<WindowRequest> {
    let session_id = input.get("sessionID")?.as_str()?.to_owned();
    let target = NavigationTarget::from_json(input.get("target")?)?;
    Some(WindowRequest { session_id, target, reference_files, filter })
}

fn parse_request(input: &Value, kind: NativeRequestKind) -> Option<NativeRequest> {
    match kind {
        NativeRequestKind::Outline(mode) => parse_outline_request(input, mode).map(NativeRequest::Outline),
        NativeRequestKind::OutlinePreview => parse_preview_request(input).map(NativeRequest::OutlinePreview),
        NativeRequestKind::Window { reference_files, filter } => {
            parse_window_request(input, reference_files, filter).map(NativeRequest::Window)
        }
    }
}

/// The file to prove for this endpoint. When two could be its database, the proof chooses here: it
/// is waited for until `choose_by`, after `before_proof`. Without `choose_by` no proof is waited for,
/// and a choice not made yet is an error.
async fn resolve_or_cached_candidate(
    app: &crate::App,
    endpoint: &Arc<crate::opencode::Endpoint>,
    endpoint_key: &EndpointKey,
    choose_by: Option<Instant>,
    before_proof: impl FnOnce(),
) -> Result<(PathBuf, Option<PathBuf>, FileIdentity), &'static str> {
    let cached = match crate::bench::fixture_database() {
        Some(db_path) => Some(CachedCandidate::Resolved { db_path, blobs_dir: None }),
        None => binding_cache().lock().unwrap_or_else(|e| e.into_inner()).candidate(endpoint_key),
    };
    match cached {
        Some(CachedCandidate::LastingFallback(cause)) => return Err(cause),
        Some(CachedCandidate::Resolved { db_path, blobs_dir }) => {
            let path_for_stat = db_path.clone();
            let file_id = tokio::task::spawn_blocking(move || FileIdentity::read(&path_for_stat))
                .await
                .map_err(|_| "candidate_stat_join")?
                .map_err(|_| "candidate_stat_failed")?;
            return Ok((db_path, blobs_dir, file_id));
        }
        None => {}
    }

    if endpoint.pid == 0 || !is_loopback_url(&endpoint.url) {
        return Err("non_local_or_unattested_endpoint");
    }
    let Some(binary) = app.native.binary() else {
        return Err("no_local_daemon_lifecycle");
    };
    if crate::opencode::launch::wsl(&binary) {
        return Err("wsl_daemon");
    }
    let Some(channel) = channel_from_version(&endpoint.version) else {
        return Err("unknown_channel");
    };
    let isolated = crate::bench::isolated_opencode();
    let config_path = app.native.config_path();
    let own = std::env::var("OPENCODE_DB").ok();
    let (usual, named) = tokio::task::spawn_blocking(move || {
        let env = if isolated {
            std::env::vars().collect()
        } else {
            crate::opencode::launch::daemon_environment_from_config(config_path.as_deref())
                .map_err(|_| "daemon_env_unavailable")?
        };
        candidates(env, own, &channel)
    })
    .await
    .map_err(|_| "candidate_resolve_join")??;
    let found = match named {
        Some(named) => {
            let deadline = choose_by.ok_or("candidate_undecided")?;
            before_proof();
            proof::of_two(app, endpoint, endpoint_key, usual, named, deadline).await?
        }
        None => usual,
    };

    binding_cache().lock().unwrap_or_else(|e| e.into_inner()).set_candidate(
        endpoint_key.clone(),
        CachedCandidate::Resolved { db_path: found.path.clone(), blobs_dir: found.blobs_dir.clone() },
    );
    Ok((found.path, found.blobs_dir, found.file_id))
}

/// The cache folder of the OpenCode this server starts, where it keeps the packages it installs. Reads the profile.
pub(crate) fn cache_directory(config_path: Option<&std::path::Path>) -> Option<PathBuf> {
    let env = if crate::bench::isolated_opencode() {
        std::env::vars().collect()
    } else {
        crate::opencode::launch::daemon_environment_from_config(config_path).ok()?
    };
    binding::opencode_cache_dir(&env)
}

/// The database of this OpenCode, when it runs on this machine.
pub(crate) async fn database(
    app: &crate::App,
    endpoint: &Arc<crate::opencode::Endpoint>,
) -> Result<PathBuf, &'static str> {
    let key = EndpointKey {
        url: endpoint.url.as_str().to_owned(),
        pid: endpoint.pid,
        version: endpoint.version.clone(),
        generation: app.native.generation(),
    };
    let deadline = Instant::now() + proof::PROOF_LIMIT;
    Ok(resolve_or_cached_candidate(app, endpoint, &key, Some(deadline), || {}).await?.0)
}

/// The database this daemon has shown it writes, where [`database`] can name a file it only expects.
pub(crate) async fn proven_database(
    app: &crate::App,
    endpoint: &Arc<crate::opencode::Endpoint>,
) -> Result<PathBuf, &'static str> {
    let key = EndpointKey {
        url: endpoint.url.as_str().to_owned(),
        pid: endpoint.pid,
        version: endpoint.version.clone(),
        generation: app.native.generation(),
    };
    let deadline = Instant::now() + proof::PROOF_LIMIT;
    let (path, _, file_id) = resolve_or_cached_candidate(app, endpoint, &key, Some(deadline), || {}).await?;
    proof::ensure(app, endpoint, &key, &path, &file_id, deadline).await?;
    Ok(path)
}

/// Names the database of `native`'s daemon, as discovery would.
#[cfg(test)]
pub(crate) fn name_test_database(native: &crate::opencode::Native, db_path: PathBuf) {
    let endpoint = native.endpoint().expect("test endpoint");
    let key = EndpointKey {
        url: endpoint.url.as_str().to_owned(),
        pid: endpoint.pid,
        version: endpoint.version.clone(),
        generation: native.generation(),
    };
    let found = CachedCandidate::Resolved { db_path, blobs_dir: None };
    binding_cache().lock().unwrap_or_else(|e| e.into_inner()).set_candidate(key, found);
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

/// Prepares a native history read BEFORE reserving response memory. Returns `None` immediately
/// (with zero config reads, HTTP probes, or memory permits) when a lasting fallback is cached.
pub(super) async fn prepare(
    app: &crate::App,
    session_id: &str,
    placement: &super::Placement,
    input: &Value,
    kind: NativeRequestKind,
    deadline: Instant,
    before_proof: impl FnOnce(),
) -> Option<NativePlan> {
    let generation = app.native.generation();
    let label = kind.label();
    if !app.native.current(&placement.endpoint) {
        return None;
    }
    let endpoint_key = EndpointKey {
        url: placement.endpoint.url.as_str().to_owned(),
        pid: placement.endpoint.pid,
        version: placement.endpoint.version.clone(),
        generation,
    };
    let mut before_proof = Some(before_proof);
    let mut release = || {
        if let Some(release) = before_proof.take() {
            release();
        }
    };
    let found =
        resolve_or_cached_candidate(app, &placement.endpoint, &endpoint_key, Some(deadline), &mut release).await;
    let (canonical_path, blobs_dir, file_id) = match found {
        Ok(found) => found,
        Err(cause) => {
            record_fallback(&endpoint_key, label, cause);
            return None;
        }
    };
    let Some(req) = parse_request(input, kind) else {
        log_fallback_once(generation, label, "invalid_native_input");
        return None;
    };
    let Some(witness) = SessionWitness::from_placement_source(placement.source()) else {
        log_fallback_once(generation, label, "missing_session_witness");
        return None;
    };
    if witness.id != session_id {
        log_fallback_once(generation, label, "session_id_mismatch");
        return None;
    }
    if proof::waits(&endpoint_key, &canonical_path, &file_id) {
        release();
    }
    let proven = proof::ensure(app, &placement.endpoint, &endpoint_key, &canonical_path, &file_id, deadline).await;
    if let Err(cause) = proven {
        record_fallback(&endpoint_key, label, cause);
        return None;
    }
    if !app.native.current(&placement.endpoint) {
        return None;
    }
    Some(NativePlan { endpoint_key, canonical_path, blobs_dir, file_id, witness, req })
}

/// Runs the prepared native SQLite history read on `spawn_blocking` while owning `mem`.
/// Always returns the caller's `mem` permit so ownership stays bounded across fallback or drop.
pub(super) async fn execute(
    app: &crate::App,
    endpoint: &Arc<crate::opencode::Endpoint>,
    plan: NativePlan,
    mem: Option<OwnedSemaphorePermit>,
) -> NativeOutcome {
    let cancel = CancellationToken::new();
    let interrupt_slot = Arc::new(Mutex::new(None::<rusqlite::InterruptHandle>));
    let guard = InterruptGuard { cancel: cancel.clone(), handle: interrupt_slot.clone() };

    let native_conn = app.native.clone();
    let endpoint_arc = Arc::clone(endpoint);
    let blobs_dir = plan.blobs_dir;
    let witness = plan.witness;
    let label = plan.req.label();
    let req = plan.req;
    let source = outline_cache::Source {
        endpoint: plan.endpoint_key.clone(),
        path: plan.canonical_path.clone(),
        file_id: plan.file_id.clone(),
    };

    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn_blocking(move || {
        let result = run_blocking(
            &native_conn,
            &endpoint_arc,
            source,
            blobs_dir.as_deref(),
            &witness,
            &req,
            &cancel,
            &interrupt_slot,
        );
        (result, mem)
    });

    let joined = tasks.join_next().await;
    drop(guard);

    let Some(Ok((outcome, mem))) = joined else {
        log_fallback_once(plan.endpoint_key.generation, label, "worker_join_failed");
        return NativeOutcome::Fallback { mem: None };
    };

    match outcome {
        Ok((payload, db_time_updated)) => NativeOutcome::Ready {
            payload,
            db_time_updated,
            ticket: NativeTicket { endpoint_key: plan.endpoint_key, canonical_path: plan.canonical_path },
            mem,
        },
        Err(BlockingError::Cancelled) => NativeOutcome::Cancelled { _mem: mem },
        Err(BlockingError::Fallback(cause)) => {
            binding_cache()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .invalidate(&plan.endpoint_key, &plan.canonical_path);
            outline_cache::forget(&plan.endpoint_key, &plan.canonical_path);
            record_fallback(&plan.endpoint_key, label, cause);
            NativeOutcome::Fallback { mem }
        }
    }
}

/// Validates the post-read session timestamp bracket against `placement.latest()`.
pub(super) fn confirm_after_read(
    generation: u64,
    action: &'static str,
    ticket: &NativeTicket,
    db_time_updated: i64,
    newest_session: &Value,
) -> bool {
    if !check_after_updated(db_time_updated, newest_session) {
        binding_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .invalidate(&ticket.endpoint_key, &ticket.canonical_path);
        outline_cache::forget(&ticket.endpoint_key, &ticket.canonical_path);
        log_fallback_once(generation, action, "session_after_bound_mismatch");
        return false;
    }
    true
}

enum BlockingError {
    Cancelled,
    Fallback(&'static str),
}

#[allow(clippy::too_many_arguments)]
fn run_blocking(
    native_conn: &crate::opencode::Native,
    endpoint: &Arc<crate::opencode::Endpoint>,
    source: outline_cache::Source,
    blobs_dir: Option<&Path>,
    witness: &SessionWitness,
    req: &NativeRequest,
    cancel: &CancellationToken,
    interrupt_slot: &Arc<Mutex<Option<rusqlite::InterruptHandle>>>,
) -> Result<(Vec<u8>, i64), BlockingError> {
    if cancel.is_cancelled() {
        return Err(BlockingError::Cancelled);
    }
    let (path, file_id) = (source.path.clone(), source.file_id.clone());
    in_snapshot(native_conn, endpoint, &path, &file_id, cancel, interrupt_slot, |conn| {
        run_in_tx(conn, source, blobs_dir, witness, req, &|| cancel.is_cancelled())
    })
}

/// Runs `read` on one read-only snapshot of the database at `path`, while its daemon and file stay
/// the ones the caller resolved.
fn in_snapshot<T>(
    native_conn: &crate::opencode::Native,
    endpoint: &Arc<crate::opencode::Endpoint>,
    path: &Path,
    file_id: &FileIdentity,
    cancel: &CancellationToken,
    interrupt_slot: &Arc<Mutex<Option<rusqlite::InterruptHandle>>>,
    read: impl FnOnce(&rusqlite::Connection) -> Result<T, BlockingError>,
) -> Result<T, BlockingError> {
    // Confirm the daemon is still running immediately before opening SQLite so we do not open a
    // stopped WAL database and trigger transient `-shm` file creation.
    // A fixture's injected daemon has no process.
    let alive = || u32::try_from(endpoint.pid).is_ok_and(crate::remote_control::lease::is_process_alive);
    if !native_conn.current(endpoint) || !(crate::bench::fixture_database().is_some() || alive()) {
        return Err(BlockingError::Fallback("daemon_not_alive"));
    }
    let conn = open_readonly(path).map_err(|_| BlockingError::Fallback("sqlite_open_error"))?;
    let current_id = FileIdentity::read(path).map_err(|_| BlockingError::Fallback("file_identity_post_open"))?;
    if &current_id != file_id {
        return Err(BlockingError::Fallback("file_identity_changed"));
    }

    let handle = conn.get_interrupt_handle();
    if let Ok(mut slot) = interrupt_slot.lock() {
        *slot = Some(handle);
    }
    let tx_res = if cancel.is_cancelled() {
        Err(BlockingError::Cancelled)
    } else if conn.execute_batch("BEGIN").is_err() {
        Err(if cancel.is_cancelled() {
            BlockingError::Cancelled
        } else {
            BlockingError::Fallback("sqlite_begin_error")
        })
    } else {
        let res = read(&conn);
        let _ = conn.execute_batch("ROLLBACK");
        res
    };
    if let Ok(mut slot) = interrupt_slot.lock() {
        *slot = None;
    }
    tx_res
}

fn run_in_tx(
    conn: &rusqlite::Connection,
    source: outline_cache::Source,
    blobs_dir: Option<&Path>,
    witness: &SessionWitness,
    req: &NativeRequest,
    cancelled: &dyn Fn() -> bool,
) -> Result<(Vec<u8>, i64), BlockingError> {
    verify_base_schema(conn).map_err(|e| match e {
        StorageError::Unsupported => BlockingError::Fallback("unexpected_base_schema"),
        StorageError::Fallback(cause) => BlockingError::Fallback(cause),
    })?;

    let (boundary, db_time_updated) = verify_session_row(conn, witness).map_err(BlockingError::Fallback)?;

    let split = match detect_split_storage(conn) {
        Ok(s) => s,
        Err(StorageError::Unsupported) => {
            let bytes = match req {
                NativeRequest::Outline(_) => {
                    serde_json::to_vec(&OutlineResult::Blocked { reason: "unsupported_storage" })
                }
                NativeRequest::OutlinePreview(_) => {
                    serde_json::to_vec(&OutlinePreviewResult::Blocked { reason: "unsupported_storage" })
                }
                NativeRequest::Window(_) => {
                    serde_json::to_vec(&WindowPayload::Blocked { reason: "unsupported_storage" })
                }
            }
            .map_err(|_| BlockingError::Fallback("serialize_error"))?;
            return Ok((bytes, db_time_updated));
        }
        Err(StorageError::Fallback(cause)) => return Err(BlockingError::Fallback(cause)),
    };

    let map_read_err = |err: ReadError| match err {
        ReadError::Cancelled => BlockingError::Cancelled,
        ReadError::Fallback(cause) => BlockingError::Fallback(cause),
    };

    let bytes = match req {
        NativeRequest::Outline(r) => {
            let result = outline_cache::with_held(source, &r.session_id, r.mode, |held| {
                read_outline_held(conn, r, boundary.as_deref(), split, held, cancelled)
            })
            .map_err(map_read_err)?;
            if cancelled() {
                return Err(BlockingError::Cancelled);
            }
            let bytes = serde_json::to_vec(&result).map_err(|_| BlockingError::Fallback("serialize_error"))?;
            if bytes.len() > MAX_OUTLINE_BYTES {
                return Err(BlockingError::Fallback("outline_exceeds_limit"));
            }
            bytes
        }
        NativeRequest::OutlinePreview(r) => {
            let result =
                read_outline_previews_in_tx(conn, r, boundary.as_deref(), split, cancelled).map_err(map_read_err)?;
            if cancelled() {
                return Err(BlockingError::Cancelled);
            }
            serde_json::to_vec(&result).map_err(|_| BlockingError::Fallback("serialize_error"))?
        }
        NativeRequest::Window(r) => {
            let bytes =
                read_window_in_tx(conn, r, boundary.as_deref(), split, blobs_dir, cancelled).map_err(map_read_err)?;
            if cancelled() {
                return Err(BlockingError::Cancelled);
            }
            bytes
        }
    };
    Ok((bytes, db_time_updated))
}
