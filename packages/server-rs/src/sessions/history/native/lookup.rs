//! Single reads against the proven database: the searches, one attachment, the image gallery, the
//! previews that check media against a staged undo and the Images conversation. `None` when the
//! database gives no answer.
use super::{
    BlockingError, InterruptGuard,
    binding::{EndpointKey, FileIdentity},
    gallery::{Gallery, WINDOW_MESSAGES, read_gallery_images, read_gallery_reference},
    gallery_image::read_gallery_image,
    in_snapshot, log_fallback_once,
    project::ReadError,
    proof, record_fallback, resolve_or_cached_candidate,
    storage::{BEFORE_REVERT, detect_split_storage, storage_directory, verify_base_schema},
    user_files::read_stored_user_file,
    witness::{SessionWitness, verify_session_row},
};
use rusqlite::{OptionalExtension, types::ValueRef};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// The longest it waits for one of the slots.
pub(crate) const SLOT_WAIT: Duration = Duration::from_secs(5);

/// A database proven to be this daemon's.
pub(super) struct Proven {
    generation: u64,
    path: PathBuf,
    pub(super) blobs_dir: Option<PathBuf>,
    file_id: FileIdentity,
    /// The request's.
    deadline: Instant,
}

/// The proof a read requires before touching the database. A proof still running is waited for as
/// long as the request allows.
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
    let found = resolve_or_cached_candidate(app, endpoint, &endpoint_key, Some(deadline), || {}).await;
    let (path, blobs_dir, file_id) = match found {
        Ok(found) => found,
        Err(cause) => {
            record_fallback(&endpoint_key, label, cause);
            return None;
        }
    };
    if let Err(cause) = proof::ensure(app, endpoint, &endpoint_key, &path, &file_id, deadline).await {
        record_fallback(&endpoint_key, label, cause);
        return None;
    }
    Some(Proven { generation, path, blobs_dir, file_id, deadline })
}

/// `sessionAttachment` for the session `placement` witnessed.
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

/// What forking the session `placement` witnessed after `message` needs: the message that follows
/// it, which OpenCode copies up to, without reading any message. `None` leaves the client to page.
pub(crate) async fn fork_boundary(
    app: &crate::App,
    placement: &crate::sessions::history::Placement,
    message: String,
    deadline: Instant,
) -> Option<Value> {
    let witness = SessionWitness::from_placement_source(placement.source())?;
    let database = proven(app, &placement.endpoint, "forkBoundary", deadline).await?;
    read_proven(app, &placement.endpoint, database, "forkBoundary", move |conn, _, cancelled| {
        verify_session_row(conn, &witness).map_err(ReadError::Fallback)?;
        let failed = |_| {
            if cancelled() { ReadError::Cancelled } else { ReadError::Fallback("fork_boundary_query") }
        };
        let target = conn
            .query_row(
                "SELECT seq, type='assistant' AND json_extract(data, '$.time.completed') IS NULL \
                 FROM session_message WHERE session_id=?1 AND id=?2",
                [&witness.id, &message],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?)),
            )
            .optional()
            .map_err(failed)?;
        let Some((seq, unfinished)) = target else { return Ok(json!({ "status": "missing" })) };
        if unfinished {
            return Ok(json!({ "status": "unfinished" }));
        }
        let next = conn
            .query_row(
                "SELECT id FROM session_message WHERE session_id=?1 AND seq>?2 ORDER BY seq LIMIT 1",
                rusqlite::params![witness.id, seq],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(failed)?;
        Ok(json!({ "status": "found", "next": next }))
    })
    .await
}

/// `images`, `imageRead` or `imageReference` in `session`, the record OpenCode just gave for it.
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
    // An OpenCode workspace is another place than the folder asked about.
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

/// Check the stored sequence under the same undo boundary as history navigation.
pub(super) fn media_visible_in_tx(
    conn: &rusqlite::Connection,
    session_id: &str,
    boundary: &str,
    message: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<bool, ReadError> {
    let sql = format!("SELECT EXISTS(SELECT 1 FROM session_message WHERE session_id=?{BEFORE_REVERT} AND id=?)");
    conn.query_row(&sql, [session_id, boundary, message], |row| row.get::<_, bool>(0))
        .map_err(|_| if cancelled() { ReadError::Cancelled } else { ReadError::Fallback("media_undo_query") })
}

/// Check the message position under the same undo boundary as history navigation.
pub(crate) async fn media_visible(
    app: &crate::App,
    endpoint: &Arc<crate::opencode::Endpoint>,
    session: &Value,
    session_id: &str,
    message: &str,
    deadline: Instant,
) -> Option<bool> {
    let witness = SessionWitness::from_placement_source(session).filter(|w| w.id == session_id)?;
    let message = message.to_owned();
    let database = proven(app, endpoint, "mediaUndo", deadline).await?;
    read_proven(app, endpoint, database, "mediaUndo", move |conn, _, cancelled| {
        let (boundary, _) = verify_session_row(conn, &witness).map_err(ReadError::Fallback)?;
        let boundary = boundary.ok_or(ReadError::Fallback("session_revert_mismatch"))?;
        media_visible_in_tx(conn, &witness.id, &boundary, &message, cancelled).map(Value::Bool)
    })
    .await?
    .as_bool()
}

/// The Images conversation at `directory` in `project`, OpenCode's own names of the location.
pub(crate) async fn images_conversation(
    app: &crate::App,
    endpoint: &Arc<crate::opencode::Endpoint>,
    directory: &str,
    project: &str,
    deadline: Instant,
) -> Option<Value> {
    /// As many of the location's root sessions as are searched before answering `unknown`.
    const SCAN: usize = 20_000;
    let database = proven(app, endpoint, "imagesConversation", deadline).await?;
    let (directory, project) = (storage_directory(directory), project.to_owned());
    read_proven(app, endpoint, database, "imagesConversation", move |conn, _, cancelled| {
        let failed = |_| {
            if cancelled() { ReadError::Cancelled } else { ReadError::Fallback("images_conversation_query") }
        };
        let mut roots = conn
            .prepare(
                "SELECT id, CASE WHEN json_valid(metadata) THEN json_extract(metadata, '$.\"codenomad.companion\"') END \
                 FROM session_v2 WHERE directory=? AND project_id=? AND workspace_id IS NULL AND parent_id IS NULL \
                 AND time_archived IS NULL ORDER BY time_created DESC, id DESC LIMIT ?",
            )
            .map_err(failed)?;
        let mut rows = roots.query(rusqlite::params![directory, project, SCAN as i64 + 1]).map_err(failed)?;
        for _ in 0..SCAN {
            let Some(row) = rows.next().map_err(failed)? else {
                return Ok(json!({ "status": "absent" }));
            };
            if matches!(row.get_ref(1).map_err(failed)?, ValueRef::Text(b"design")) {
                let id: String = row.get(0).map_err(failed)?;
                return Ok(json!({ "status": "found", "sessionID": id, "created": false }));
            }
        }
        let more = rows.next().map_err(failed)?.is_some();
        Ok(json!({ "status": if more { "unknown" } else { "absent" } }))
    })
    .await
}

/// Runs `read` on one snapshot of the proven database.
pub(super) async fn read_proven(
    app: &crate::App,
    endpoint: &Arc<crate::opencode::Endpoint>,
    database: Proven,
    label: &'static str,
    read: impl FnOnce(&rusqlite::Connection, bool, &dyn Fn() -> bool) -> Result<Value, ReadError> + Send + 'static,
) -> Option<Value> {
    read_proven_or_cause(app, endpoint, database, label, read).await.ok()
}

/// [`read_proven`], telling why nothing was read.
pub(super) async fn read_proven_or_cause(
    app: &crate::App,
    endpoint: &Arc<crate::opencode::Endpoint>,
    database: Proven,
    label: &'static str,
    read: impl FnOnce(&rusqlite::Connection, bool, &dyn Fn() -> bool) -> Result<Value, ReadError> + Send + 'static,
) -> Result<Value, &'static str> {
    // Bounds the memory of concurrent reads: a third one waits.
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let Proven { generation, path, file_id, deadline, .. } = database;
    let until = deadline.min(Instant::now() + SLOT_WAIT);
    let Ok(Ok(slot)) = tokio::time::timeout_at(until, SLOTS.acquire()).await else {
        log_fallback_once(generation, label, "slots_busy");
        return Err("slots_busy");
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
    let cause = match joined {
        Some(Ok(Ok(value))) => return Ok(value),
        Some(Ok(Err(BlockingError::Cancelled))) => return Err("cancelled"),
        Some(Ok(Err(BlockingError::Fallback(cause)))) => cause,
        _ => "worker_join_failed",
    };
    log_fallback_once(generation, label, cause);
    Err(cause)
}
