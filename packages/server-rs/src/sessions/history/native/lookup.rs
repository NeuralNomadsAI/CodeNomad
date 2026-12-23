//! Single reads against the proven database: the searches, one attachment and the image gallery.
use super::{
    BlockingError, InterruptGuard,
    binding::{EndpointKey, FileIdentity},
    gallery::{Gallery, WINDOW_MESSAGES, read_gallery_images, read_gallery_reference},
    gallery_image::read_gallery_image,
    in_snapshot, log_fallback_once,
    project::ReadError,
    proof, record_fallback, resolve_or_cached_candidate,
    storage::{detect_split_storage, verify_base_schema},
    user_files::read_stored_user_file,
    witness::{SessionWitness, verify_session_row},
};
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// How long a single read waits for a proof before the plugin answers it instead.
const PROOF_WAIT: Duration = Duration::from_millis(500);

/// A database proven to be this daemon's.
pub(super) struct Proven {
    generation: u64,
    path: PathBuf,
    blobs_dir: Option<PathBuf>,
    file_id: FileIdentity,
}

/// The proof a read that no session witnesses, such as a search across a project, requires.
pub(super) async fn proven(
    app: &crate::App,
    endpoint: &Arc<crate::opencode::Endpoint>,
    label: &'static str,
    deadline: Instant,
) -> Option<Proven> {
    let generation = app.native.generation();
    if !app.native.current(endpoint) {
        return None;
    }
    let endpoint_key = EndpointKey {
        url: endpoint.url.as_str().to_owned(),
        pid: endpoint.pid,
        version: endpoint.version.clone(),
        generation,
    };
    let (path, blobs_dir, file_id) = match resolve_or_cached_candidate(app, endpoint, &endpoint_key).await {
        Ok(found) => found,
        Err(cause) => {
            record_fallback(&endpoint_key, label, cause);
            return None;
        }
    };
    let wait = deadline.min(Instant::now() + PROOF_WAIT);
    if let Err(cause) = proof::ensure(app, endpoint, &endpoint_key, &path, &file_id, wait).await {
        record_fallback(&endpoint_key, label, cause);
        return None;
    }
    Some(Proven { generation, path, blobs_dir, file_id })
}

/// The plugin's `sessionAttachment` for the session `placement` witnessed. `None` sends the request
/// to the plugin.
pub(crate) async fn attachment(
    app: &crate::App,
    placement: &crate::sessions::history::Placement,
    input: Value,
    deadline: Instant,
) -> Option<Value> {
    let witness = SessionWitness::from_placement_source(placement.source())?;
    if input["sessionID"] != witness.id {
        return None;
    }
    let database = proven(app, &placement.endpoint, "attachment", deadline).await?;
    let blobs_dir = database.blobs_dir.clone();
    read_proven(app, &placement.endpoint, database, "attachment", move |conn, _, cancelled| {
        let (boundary, _) = verify_session_row(conn, &witness).map_err(ReadError::Fallback)?;
        read_stored_user_file(conn, blobs_dir.as_deref(), &input, boundary.as_deref(), cancelled)
    })
    .await
}

/// The plugin's `images`, `imageRead` or `imageReference` in `session`, the record OpenCode just gave
/// for it. `None` sends the request to the plugin.
pub(crate) async fn images(
    app: &crate::App,
    endpoint: &Arc<crate::opencode::Endpoint>,
    session: &Value,
    method: &str,
    input: &Value,
    deadline: Instant,
) -> Option<Value> {
    let (method, label) = match method {
        "images" => ("images", "gallery"),
        "imageRead" => ("imageRead", "galleryImage"),
        "imageReference" => ("imageReference", "galleryReference"),
        _ => return None,
    };
    let witness = SessionWitness::from_placement_source(session)?;
    // An OpenCode workspace is another place than the folder the plugin is asked at.
    if input["sessionID"] != witness.id || witness.workspace_id.is_some() {
        return None;
    }
    let database = proven(app, endpoint, label, deadline).await?;
    let blobs_dir = database.blobs_dir.clone();
    let input = input.clone();
    read_proven(app, endpoint, database, label, move |conn, split, cancelled| {
        let (boundary, _) = verify_session_row(conn, &witness).map_err(ReadError::Fallback)?;
        let (blobs_dir, boundary) = (blobs_dir.as_deref(), boundary.as_deref());
        let gallery = Gallery {
            conn,
            split,
            blobs_dir,
            session_id: &witness.id,
            project_id: &witness.project_id,
            directory: &witness.directory,
            boundary,
            cancelled,
        };
        match method {
            "images" => read_gallery_images(gallery, &input, WINDOW_MESSAGES),
            "imageRead" => read_gallery_image(conn, blobs_dir, split, &input, boundary, cancelled),
            _ => read_gallery_reference(gallery, &input),
        }
    })
    .await
}

/// Runs `read` on one snapshot of the proven database. `None` sends the request to the plugin.
pub(super) async fn read_proven(
    app: &crate::App,
    endpoint: &Arc<crate::opencode::Endpoint>,
    database: Proven,
    label: &'static str,
    read: impl FnOnce(&rusqlite::Connection, bool, &dyn Fn() -> bool) -> Result<Value, ReadError> + Send + 'static,
) -> Option<Value> {
    // Bounds the memory of concurrent reads. A third one does not queue for long, since the plugin
    // answers it; without a plugin it would wait until the request's deadline.
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    const SLOT_WAIT: Duration = Duration::from_millis(250);
    let Proven { generation, path, file_id, .. } = database;
    let Ok(Ok(slot)) = tokio::time::timeout(SLOT_WAIT, SLOTS.acquire()).await else {
        log_fallback_once(generation, label, "slots_busy");
        return None;
    };
    let cancel = CancellationToken::new();
    let interrupt_slot = Arc::new(Mutex::new(None::<rusqlite::InterruptHandle>));
    let guard = InterruptGuard { cancel: cancel.clone(), handle: interrupt_slot.clone() };
    let native_conn = app.native.clone();
    let endpoint = Arc::clone(endpoint);
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn_blocking(move || {
        let _slot = slot;
        in_snapshot(&native_conn, &endpoint, &path, &file_id, &cancel, &interrupt_slot, |conn| {
            verify_base_schema(conn).map_err(|_| BlockingError::Fallback("unexpected_base_schema"))?;
            let split = detect_split_storage(conn).map_err(|_| BlockingError::Fallback("unsupported_storage"))?;
            read(conn, split, &|| cancel.is_cancelled()).map_err(|error| match error {
                ReadError::Cancelled => BlockingError::Cancelled,
                ReadError::Fallback(cause) => BlockingError::Fallback(cause),
            })
        })
    });
    let joined = tasks.join_next().await;
    drop(guard);
    match joined {
        Some(Ok(Ok(value))) => Some(value),
        Some(Ok(Err(BlockingError::Cancelled))) => None,
        Some(Ok(Err(BlockingError::Fallback(cause)))) => {
            log_fallback_once(generation, label, cause);
            None
        }
        _ => {
            log_fallback_once(generation, label, "worker_join_failed");
            None
        }
    }
}
