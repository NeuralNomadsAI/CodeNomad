//! The only door to a write in OpenCode's database. Each write has OpenCode store a fresh value
//! first, then holds that value and `claim-fence.ts`'s checks under the same `BEGIN IMMEDIATE` as
//! the job. The job must be short: OpenCode's own writes wait for it on its main thread.
use super::{
    super::{
        binding::{EndpointKey, FileIdentity},
        binding_cache, proof, resolve_or_cached_candidate,
        storage::{detect_split_storage, storage_directory, verify_base_schema},
    },
    Target, audit,
};
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, config::DbConfig, params};
use std::{
    cell::Cell,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Beside the reads' key, so a read proving meanwhile does not replace the value.
const KEY: &str = "write";
/// Waiting for OpenCode's lock blocks nobody; a longer one means it is busy.
const BUSY: Duration = Duration::from_secs(1);
/// How long a prune may hold the lock: OpenCode's own writes wait 5 s for it, on its main thread.
pub(super) const HELD: Duration = Duration::from_secs(1);

/// How long a write goes on while another server writes to the same database.
const CONTENDED: Duration = Duration::from_secs(10);

/// The value OpenCode stored for one write, and whether that OpenCode is still connected with its
/// database file in place.
pub(super) struct Marker {
    pub(super) value: String,
    pub(super) revision: i64,
    pub(super) unchanged: Box<dyn Fn() -> bool + Send>,
    /// Set when the lock was taken or another value stored: the write is then worth trying again.
    pub(super) contended: Cell<bool>,
}

/// The plugin's `blocked` reason for an SQLite failure.
pub(super) fn reason(error: rusqlite::Error) -> &'static str {
    match error.sqlite_error_code() {
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked | ErrorCode::OperationInterrupted) => {
            "maintenance_required"
        }
        _ => "unsupported_storage",
    }
}

/// Whether `conn` holds the value stored for this write. A later one is another server's, so the
/// write is tried again; no value or an older one means the file is not the daemon's.
fn holds(conn: &Connection, marker: &Marker) -> Result<(), &'static str> {
    if proof::holds(conn, KEY, &marker.value, marker.revision) {
        Ok(())
    } else if proof::replaced(conn, KEY, marker.revision) {
        marker.contended.set(true);
        Err("maintenance_required")
    } else {
        Err("unsupported_storage")
    }
}

/// What a write requires, inside its transaction. `Err` is the plugin's `blocked` reason.
fn fence(conn: &Connection, marker: &Marker, target: &Target<'_>) -> Result<(), &'static str> {
    let databases: i64 =
        conn.query_row("SELECT count(*) FROM pragma_database_list", [], |row| row.get(0)).map_err(reason)?;
    if databases != 1 || !audit::audited(conn).map_err(reason)? {
        return Err("unsupported_storage");
    }
    holds(conn, marker)?;
    verify_base_schema(conn).and_then(|()| detect_split_storage(conn)).map_err(|_| "unsupported_storage")?;
    // OpenCode commits its claim before a run starts, so this transaction either sees it or
    // excludes it until it ends. Never set or release it here: it also drives crash recovery.
    let session = conn
        .query_row(
            "SELECT directory=?2 AND project_id=?3 AND workspace_id IS NULL, \
             time_suspended IS NULL AND time_compacting IS NULL AND revert IS NULL FROM session_v2 WHERE id=?1",
            params![target.session, storage_directory(target.directory), target.project],
            |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?)),
        )
        .optional()
        .map_err(reason)?;
    let Some((true, idle)) = session else {
        return Err("not_deletable");
    };
    if !idle {
        return Err("maintenance_required");
    }
    // A session another instance owns, or with stored events, would replay the removed content.
    let replayed: bool = conn
        .query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM event_sequence WHERE aggregate_id=?1 AND owner_id IS NULL) \
             OR EXISTS(SELECT 1 FROM event WHERE aggregate_id=?1)",
            [target.session],
            |row| row.get(0),
        )
        .map_err(reason)?;
    if replayed { Err("unsupported_storage") } else { Ok(()) }
}

/// Runs `job` under the write lock once the fence passes, and commits what it did only when it
/// succeeds within [`HELD`].
pub(super) fn locked<T>(
    conn: &mut Connection,
    marker: &Marker,
    target: &Target<'_>,
    job: impl FnOnce(&Connection) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    timed(conn, marker, target, HELD, job).0
}

/// [`locked`] with its own `limit`, and whether the lock was held that long or more. Waiting for it
/// does not count.
pub(super) fn timed<T>(
    conn: &mut Connection,
    marker: &Marker,
    target: &Target<'_>,
    limit: Duration,
    job: impl FnOnce(&Connection) -> Result<T, &'static str>,
) -> (Result<T, &'static str>, bool) {
    let begun = audit::references().and_then(|_| conn.execute_batch("BEGIN IMMEDIATE"));
    if let Err(error) = begun {
        let refused = reason(error);
        marker.contended.set(marker.contended.get() || refused == "maintenance_required");
        return (Err(refused), false);
    }
    let started = Instant::now();
    // Stops a statement still running at the limit; the check below covers the rest of the job.
    let cut = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cut);
    let over = move || {
        let over = started.elapsed() >= limit;
        flag.fetch_or(over, Ordering::Relaxed);
        over
    };
    let done = conn.progress_handler(1000, Some(over)).map_err(reason).and_then(|()| {
        let done = fence(conn, marker, target).and_then(|()| job(conn));
        // Before `COMMIT` and `ROLLBACK`, which must not be stopped.
        conn.progress_handler(0, None::<fn() -> bool>).map_err(reason)?;
        done
    });
    let done = match done {
        // A stopped statement reports whatever its caller makes of a failure: the cause is time.
        // Any other failure keeps its reason, however long it took.
        Err(_) if cut.load(Ordering::Relaxed) => Err("maintenance_required"),
        done => done.and_then(|value| {
            if started.elapsed() >= limit {
                return Err("maintenance_required");
            }
            // Gone or replaced while the job ran.
            if !(marker.unchanged)() {
                return Err("unavailable");
            }
            conn.execute_batch("COMMIT").map_err(reason)?;
            Ok(value)
        }),
    };
    if !conn.is_autocommit() {
        let _ = conn.execute_batch("ROLLBACK");
    }
    (done, started.elapsed() >= limit)
}

/// Opens the proven database for a write, never creating it.
fn open(path: &Path, file_id: &FileIdentity) -> Result<Connection, &'static str> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags).map_err(reason)?;
    if FileIdentity::read(path).ok().as_ref() != Some(file_id) {
        return Err("unavailable");
    }
    conn.busy_timeout(BUSY).map_err(reason)?;
    // OpenCode sets WAL at every opening: any other mode is not a database we know.
    let journal: String = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0)).map_err(reason)?;
    if journal != "wal" {
        return Err("unsupported_storage");
    }
    // Removed messages take their split parts with them. `NORMAL`, as OpenCode itself commits, so
    // no commit waits for the disk while holding the lock.
    // Statement journals in memory, so none is opened or deleted on disk under the lock.
    conn.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=NORMAL; PRAGMA temp_store=MEMORY")
        .map_err(reason)?;
    // A checkpoint on close takes the database exclusively. After a commit, SQLite's passive one
    // is kept: it takes no write lock, and spares OpenCode doing it in its own next commit.
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true).map_err(reason)?;
    Ok(conn)
}

/// [`open`], then holds the daemon to the first file it was seen writing at this path.
pub(super) fn opened(
    path: &Path,
    file_id: &FileIdentity,
    endpoint: &EndpointKey,
    marker: &Marker,
) -> Result<Connection, &'static str> {
    let conn = open(path, file_id)?;
    // Only a file holding the value is recorded: another one must not take its place.
    holds(&conn, marker)?;
    // On macOS and Linux a main file replaced under a running daemon is read through its old log,
    // which passes the proof.
    if !binding_cache().lock().unwrap_or_else(|e| e.into_inner()).pin(endpoint, path, file_id) {
        return Err("unsupported_storage");
    }
    Ok(conn)
}

/// The session a write is for, owned for the blocking task.
pub(crate) struct Owner {
    pub(crate) session: String,
    pub(crate) directory: String,
    pub(crate) project: String,
}

/// Gives `job` this daemon's database, proven for one write. Whatever it writes to history goes
/// through [`locked`] with the value and session given. Two servers can write at once: the one
/// that finds the lock taken or another value stored runs `job` again with a new proof, for up to
/// [`CONTENDED`]. Receipts make that safe. `job` is given what its last run returned. Once `wanted`
/// says no, no further run starts. Returns what the last run returned, and why the write stopped
/// if it ended before another one.
pub(super) async fn write<T: Clone + Send + 'static>(
    app: &crate::App,
    endpoint: &Arc<crate::opencode::Endpoint>,
    owner: Owner,
    wanted: impl Fn() -> bool + Send + Sync,
    job: impl Fn(Option<T>, &mut Connection, &Marker, &Target<'_>, Option<&Path>) -> T + Send + Sync + 'static,
) -> (Option<T>, Result<(), &'static str>) {
    // The key holds one value, kept until its transaction ends.
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    if !app.native.current(endpoint) {
        return (None, Err("unavailable"));
    }
    let endpoint_key = EndpointKey {
        url: endpoint.url.as_str().to_owned(),
        pid: endpoint.pid,
        version: endpoint.version.clone(),
        generation: app.native.generation(),
    };
    let deadline = tokio::time::Instant::now() + proof::PROOF_LIMIT;
    let found = resolve_or_cached_candidate(app, endpoint, &endpoint_key, Some(deadline), || {}).await;
    let Ok((path, blobs_dir, file_id)) = found else {
        return (None, Err("unsupported_storage"));
    };

    let mut one = ONE.lock().await;
    let (job, owner) = (Arc::new(job), Arc::new(owner));
    let started = Instant::now();
    let mut last = None;
    loop {
        // Asked after the wait for `ONE`, and again after the proof, which can take long.
        if !wanted() {
            return (last, Err("unavailable"));
        }
        let value = uuid::Uuid::new_v4().to_string();
        let proven = tokio::time::timeout(proof::PROOF_LIMIT, proof::write(&app.native, endpoint, KEY, &value)).await;
        let revision = match proven {
            Ok(Ok(revision)) if wanted() => revision,
            Ok(Err(cause)) if cause == proof::NO_ROUTE => return (last, Err("unsupported_storage")),
            _ => return (last, Err("unavailable")),
        };
        let (native, daemon) = (app.native.clone(), Arc::clone(endpoint));
        let (database, proven) = (path.clone(), file_id.clone());
        let unchanged = Box::new(move || {
            native.current(&daemon)
                && u32::try_from(daemon.pid).is_ok_and(crate::remote_control::lease::is_process_alive)
                && FileIdentity::read(&database).ok().as_ref() == Some(&proven)
        });
        let marker = Marker { value, revision, unchanged, contended: Cell::new(false) };
        let (job, owner, endpoint_key) = (Arc::clone(&job), Arc::clone(&owner), endpoint_key.clone());
        let (path, blobs_dir, file_id) = (path.clone(), blobs_dir.clone(), file_id.clone());
        let before = last.clone();
        // Not cancelled with the request: the transaction commits or rolls back whole.
        let ran = tokio::task::spawn_blocking(move || {
            let run = || {
                if !(marker.unchanged)() {
                    return Err("unavailable");
                }
                let mut conn = opened(&path, &file_id, &endpoint_key, &marker)?;
                let target = Target { session: &owner.session, directory: &owner.directory, project: &owner.project };
                Ok(job(before, &mut conn, &marker, &target, blobs_dir.as_deref()))
            };
            let done = run();
            (done, marker.contended.get(), one)
        })
        .await;
        let Ok((done, contended, held)) = ran else {
            return (last, Err("unavailable"));
        };
        let ended = done.map(|reply| last = Some(reply));
        if !contended || started.elapsed() >= CONTENDED {
            return (last, ended);
        }
        one = held;
        // A random pause, so that two servers do not keep meeting.
        let pause = 20 + u64::from(uuid::Uuid::new_v4().as_bytes()[0]);
        tokio::time::sleep(Duration::from_millis(pause)).await;
    }
}
