//! Persistent panel-scripts store (`panel-scripts.json`), byte-validated read cache, cross-process
//! lock, grant checks, agents lease access, and serialized integration follow-up queue.

use std::{
    collections::HashSet,
    fs::{File, OpenOptions},
    io::Read,
    path::{Path as FsPath, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

use axum::http::StatusCode as Status;
use serde_json::{Value, json};

use super::super::{CONFLICT, DISABLED, Failure, LIMIT, MISSING, UNAVAILABLE};
use super::package::{Record, agent_files_for, agents_lease_for, runnable};
use crate::{App, Shared, auth::Principal, plugin_controls::snapshot::ControlLocation, storage};

pub(super) const STORE: &str = "panel-scripts.json";
pub(super) const STORE_LOCK: &str = "panel-scripts.lock";
const STORE_LIMIT: usize = 16 * 1024 * 1024;
const STORE_CACHE_CAP: usize = 8;
const STORE_LOCK_WAIT: Duration = Duration::from_secs(2);
const STORE_LOCK_POLL: Duration = Duration::from_millis(10);

/// The store lock is held by another write: worth another try, unlike any other failure.
pub(in crate::extensions) const BUSY: Failure = (Status::SERVICE_UNAVAILABLE, "busy");

pub(super) struct CachedStore {
    pub(super) path: PathBuf,
    raw: Vec<u8>,
    records: Arc<Vec<Record>>,
}

pub(super) static STORE_CACHE: LazyLock<Mutex<Vec<CachedStore>>> = LazyLock::new(|| Mutex::new(Vec::new()));

/// The stored records as written, including those this version cannot run.
fn stored(app: &App) -> Result<Vec<Value>, Failure> {
    let data = storage::read_bounded(&app.data.join(STORE), json!({"version":1,"records":[]}), STORE_LIMIT)
        .map_err(|_| UNAVAILABLE)?;
    match (data["version"].as_u64(), data["records"].as_array()) {
        (Some(1), Some(records)) if records.len() <= 32 => Ok(records.clone()),
        _ => Err(UNAVAILABLE),
    }
}

/// A stored record this version runs. An older (Luau) or a newer package is not one: it stays
/// hidden and kept, so that it never takes the other packages down with it.
fn known(raw: &Value) -> Option<Record> {
    let row: Record = serde_json::from_value(raw.clone()).ok()?;
    runnable(&row).then_some(row)
}

fn read_store_bytes(path: &FsPath) -> Result<Option<Vec<u8>>, Failure> {
    match File::open(path) {
        Ok(file) => {
            let mut bytes = Vec::new();
            file.take((STORE_LIMIT + 1) as u64).read_to_end(&mut bytes).map_err(|_| UNAVAILABLE)?;
            if bytes.len() > STORE_LIMIT { Err(UNAVAILABLE) } else { Ok(Some(bytes)) }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(UNAVAILABLE),
    }
}

fn parse_store_bytes(bytes: &[u8]) -> Result<Vec<Record>, Failure> {
    let data: Value = serde_json::from_slice(bytes).map_err(|_| UNAVAILABLE)?;
    let raw_records = match (data["version"].as_u64(), data["records"].as_array()) {
        (Some(1), Some(records)) if records.len() <= 32 => records,
        _ => return Err(UNAVAILABLE),
    };
    let rows: Vec<Record> = raw_records.iter().filter_map(known).collect();
    let mut ids = HashSet::new();
    let unique = rows.iter().all(|row| ids.insert(row.manifest.id.as_str()));
    drop(ids);
    if unique { Ok(rows) } else { Err(UNAVAILABLE) }
}

/// Reads and validates the store, reusing the parsed records when the exact on-disk bytes are
/// unchanged so hot-path grant checks and reads do not re-parse megabytes of JSON per call.
pub(super) fn read_cached(app: &App) -> Result<Arc<Vec<Record>>, Failure> {
    let path = app.data.join(STORE);
    let Some(bytes) = read_store_bytes(&path)? else {
        invalidate_store_cache(app);
        return Ok(Arc::new(Vec::new()));
    };
    if let Ok(cache) = STORE_CACHE.lock()
        && let Some(entry) = cache.iter().find(|entry| entry.path == path && entry.raw == bytes)
    {
        return Ok(Arc::clone(&entry.records));
    }
    let records = Arc::new(parse_store_bytes(&bytes)?);
    if let Ok(mut cache) = STORE_CACHE.lock() {
        if let Some(pos) = cache.iter().position(|entry| entry.path == path) {
            cache.remove(pos);
        } else if cache.len() >= STORE_CACHE_CAP {
            cache.remove(0);
        }
        cache.push(CachedStore { path, raw: bytes, records: Arc::clone(&records) });
    }
    Ok(records)
}

fn invalidate_store_cache(app: &App) {
    let path = app.data.join(STORE);
    if let Ok(mut cache) = STORE_CACHE.lock() {
        cache.retain(|entry| entry.path != path);
    }
}

pub(in crate::extensions) fn read(app: &App) -> Result<Vec<Record>, Failure> {
    Ok((*read_cached(app)?).clone())
}

/// Writes `records` beside the stored ones this version cannot run, except one that a record of
/// the same id replaces.
pub(super) fn persist(app: &App, records: &[Record]) -> Result<(), Failure> {
    let mut all: Vec<Value> = stored(app)?
        .into_iter()
        .filter(|raw| {
            known(raw).is_none() && !records.iter().any(|row| raw["manifest"]["id"] == row.manifest.id.as_str())
        })
        .collect();
    all.extend(records.iter().map(|row| json!(row)));
    let value = json!({"version":1,"records":all});
    if all.len() > 32 || value.to_string().len() > STORE_LIMIT {
        return Err(LIMIT);
    }
    storage::write(&app.data.join(STORE), &value).map_err(|_| UNAVAILABLE)?;
    invalidate_store_cache(app);
    Ok(())
}

fn try_lock_store(app: &App) -> Result<File, Failure> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(app.data.join(STORE_LOCK))
        .map_err(|_| UNAVAILABLE)?;
    file.try_lock().map_err(|_| BUSY)?;
    Ok(file)
}

// Keep the comparison and atomic write together even when backends share a profile.
fn lock_store(app: &App) -> Result<File, Failure> {
    let deadline = std::time::Instant::now() + STORE_LOCK_WAIT;
    loop {
        match try_lock_store(app) {
            Ok(file) => return Ok(file),
            Err(failure) if failure == BUSY => {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    return Err(UNAVAILABLE);
                }
                std::thread::sleep(remaining.min(STORE_LOCK_POLL));
            }
            Err(failure) => return Err(failure),
        }
    }
}

pub(in crate::extensions) fn save(app: &App, records: &[Record]) -> Result<(), Failure> {
    persist(app, records)?;
    app.emit(json!({"type":"storage.stateChanged","owner":"panelScripts","value":{}}));
    crate::bundled_plugins::lifecycle::refresh_agents(agents_lease_for(records));
    crate::extensions::opencode_files::CHANGED.notify_one();
    Ok(())
}

/// Puts the reviewed `record` among `data`. A replacement respects a previous opt-out
/// under the store lock. `seen` is the installed digest the caller read before deciding
/// (`Some(None)`: not installed); another digest by now means the package changed meanwhile.
/// `false`: these exact bytes are already installed, nothing changes.
pub(super) fn place(data: &mut Vec<Record>, mut record: Record, seen: Option<Option<&str>>) -> Result<bool, Failure> {
    let position = data.iter().position(|row| row.manifest.id == record.manifest.id);
    if seen.is_some_and(|seen| seen != position.map(|position| data[position].digest.as_str())) {
        return Err(CONFLICT);
    }
    if let Some(position) = position
        && data[position].digest == record.digest
    {
        if data[position].plugin_id == record.plugin_id {
            return Ok(false);
        }
        // Backfilling legacy `None -> Some(effective_plugin_id)` keeps the existing trust binding;
        // changing ownership to a different plugin falls through as a replacement.
        if data[position].plugin_id.is_none()
            && record.plugin_id.as_deref() == Some(data[position].effective_plugin_id())
        {
            data[position].plugin_id = record.plugin_id;
            return Ok(true);
        }
    }
    if let Some(position) = position {
        let previous = data.remove(position);
        record.enabled &= previous.enabled;
        record.preferences = previous.preferences;
    }
    data.push(record);
    Ok(true)
}

/// Runs a locked panel-scripts store mutation on Tokio's blocking pool so lock contention waits
/// and atomic fsync writes never block the single-threaded async reactor.
pub(in crate::extensions) async fn with_store_lock<T: Send + 'static>(
    app: &Shared,
    f: impl FnOnce(&App) -> Result<T, Failure> + Send + 'static,
) -> Result<T, Failure> {
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let _locked = lock_store(&app)?;
        f(&app)
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}

#[cfg(test)]
pub(in crate::extensions) fn store(app: &App, record: Record, seen: Option<Option<&str>>) -> Result<Value, Failure> {
    let _locked = lock_store(app)?;
    let mut data = read(app)?;
    if place(&mut data, record, seen)? {
        save(app, &data)?;
    }
    Ok(json!({"installed":true}))
}

pub(in crate::extensions) async fn store_async(
    app: &Shared,
    record: Record,
    seen: Option<Option<String>>,
) -> Result<Value, Failure> {
    with_store_lock(app, move |app| {
        let mut data = read(app)?;
        if place(&mut data, record, seen.as_ref().map(|seen| seen.as_deref()))? {
            save(app, &data)?;
        }
        Ok(json!({"installed":true,"activationHandled":true}))
    })
    .await
}

/// The installed packages this version runs.
pub(in crate::extensions) fn installed(app: &App) -> Result<Arc<Vec<Record>>, Failure> {
    read_cached(app)
}

/// Replaces the installed package of `record`'s id, still at exactly `seen`, by `record` with its enabled
/// state and preferences: an update the user already consented to (see `follow_integration_panels`).
pub(in crate::extensions) fn follow(app: &App, record: Record, seen: &str) -> Result<(), Failure> {
    let _locked = try_lock_store(app)?;
    let mut data = read(app)?;
    let position =
        data.iter().position(|row| row.manifest.id == record.manifest.id && row.digest == seen).ok_or(CONFLICT)?;
    // In place: the panel keeps its tab position.
    let previous = std::mem::replace(&mut data[position], record);
    (data[position].enabled, data[position].preferences) = (previous.enabled, previous.preferences);
    if data[position].plugin_id.is_none() {
        data[position].plugin_id = previous.plugin_id;
    }
    save(app, &data)
}

pub(super) fn with_granted<T>(
    app: &App,
    id: &str,
    exact: &str,
    f: impl FnOnce(&Record) -> Result<T, Failure>,
) -> Result<T, Failure> {
    let rows = read_cached(app)?;
    let record = rows.iter().find(|row| row.manifest.id == id).ok_or(MISSING)?;
    if record.digest != exact {
        return Err(CONFLICT);
    }
    if !record.enabled {
        return Err(DISABLED);
    }
    f(record)
}

/// Verifies the enabled package `id` is still at exactly `exact`, without cloning its modules.
pub(in crate::extensions) fn granted_check(app: &App, id: &str, exact: &str) -> Result<(), Failure> {
    with_granted(app, id, exact, |_| Ok(()))
}

/// Verifies the enabled package `id` is at `exact` and holds `permission`, without cloning its modules.
pub(in crate::extensions) fn granted_permission(
    app: &App,
    id: &str,
    exact: &str,
    permission: &str,
) -> Result<(), Failure> {
    with_granted(app, id, exact, |record| {
        if record.manifest.permissions.iter().any(|held| held == permission) { Ok(()) } else { Err(DISABLED) }
    })
}

pub(crate) fn agents_lease(app: &App) -> String {
    read_cached(app).map(|rows| agents_lease_for(&rows)).unwrap_or_default()
}

/// The store and the agent and skill files of its enabled extensions; `None` when it cannot be read.
pub(crate) fn agent_files(app: &App) -> Option<(PathBuf, serde_json::Map<String, Value>)> {
    Some((app.data.join(STORE), agent_files_for(&read_cached(app).ok()?)))
}

/// One integration panel follow-up at a time; the latest request made meanwhile runs right after it.
type FollowTarget = (String, ControlLocation, Option<HashSet<String>>);
/// Requests made meanwhile wait their turn, one per workspace and location (the latest one for each).
struct Following {
    running: bool,
    again: Vec<(Principal, FollowTarget)>,
}
static FOLLOWING: Mutex<Following> = Mutex::new(Following { running: false, again: Vec::new() });

pub(in crate::extensions) fn merge_follow_active_ids(
    existing: Option<HashSet<String>>,
    incoming: Option<HashSet<String>>,
) -> Option<HashSet<String>> {
    match (existing, incoming) {
        (Some(mut a), Some(b)) => {
            a.extend(b);
            Some(a)
        }
        (None, _) | (_, None) => None,
    }
}

/// Checks, in the background, whether active integrations at `target`'s workspace and location ship newer
/// versions of installed panels.
pub(crate) fn follow_integrations(app: &Shared, principal: &Principal, target: FollowTarget) {
    {
        let mut state = FOLLOWING.lock().unwrap();
        if state.running {
            let same = |(_, (workspace, location, _)): &(Principal, FollowTarget)| {
                *workspace == target.0 && location.directory == target.1.directory
            };
            // One per workspace and location (so bounded by them): the latest request replaces the one waiting,
            // in its place in line, unioning active integration IDs so a concurrent read never drops a newly
            // active plugin; revoked sessions leave.
            state.again.retain(|queued| !queued.0.0.is_cancelled());
            match state.again.iter_mut().find(|queued| same(queued)) {
                Some(queued) => {
                    let merged = merge_follow_active_ids(queued.1.2.take(), target.2);
                    *queued = (principal.clone(), (target.0, target.1, merged));
                }
                None => state.again.push((principal.clone(), target)),
            }
            return;
        }
        state.running = true;
    }
    let (app, mut principal, mut target) = (app.clone(), principal.clone(), target);
    tokio::spawn(async move {
        loop {
            super::super::scripts_integration::follow_integration_panels(app.clone(), principal, target).await;
            let mut state = FOLLOWING.lock().unwrap();
            match (!state.again.is_empty()).then(|| state.again.remove(0)) {
                Some(next) => (principal, target) = next,
                None => {
                    state.running = false;
                    return;
                }
            }
        }
    });
}
