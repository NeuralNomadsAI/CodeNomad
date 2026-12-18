//! Persistence, schema validation, workspace scoping, and one-time legacy JSON migration
//! for session favorites stored under `sessionFavorites` in `state.yaml`.
use crate::{
    App, Workspace,
    settings::{Failure, Kind, document::Doc},
    storage,
};
use axum::http::StatusCode as Status;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::Path as FsPath,
    sync::{Mutex, atomic::Ordering::Relaxed},
};

pub(super) type Entries = BTreeMap<String, Vec<String>>;
pub(super) type Store = BTreeMap<String, Entries>;
// Keep reads out of the gap between the state.yaml rename and its revision increment.
static SNAPSHOT_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug)]
pub(super) struct Snapshot {
    pub(super) records: Store,
    pub(super) revision: u64,
}

impl std::ops::Deref for Snapshot {
    type Target = Store;

    fn deref(&self) -> &Store {
        &self.records
    }
}

pub(super) const OWNER: &str = "sessionFavorites";
pub(super) const LEGACY_FILE: &str = "session-favorites.json";
const MAX_FILE: usize = 8 * 1024 * 1024;
pub(super) const MAX_FAVORITES: usize = 512;

fn any_session_id_ok(id: &str) -> bool {
    id.starts_with("ses")
        && (4..=514).contains(&id.len())
        && id.bytes().all(|v| v.is_ascii_alphanumeric() || matches!(v, b'_' | b'-'))
}
pub(super) fn id_ok(id: &str) -> bool {
    any_session_id_ok(id) && !id.starts_with("ses_cn_schedule_")
}
fn valid_store(state: &Store, check_id: fn(&str) -> bool) -> bool {
    state.iter().all(|(scope, entries)| {
        scope.len() == 64
            && scope.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            && entries
                .iter()
                .all(|(id, ancestors)| check_id(id) && ancestors.len() <= 64 && ancestors.iter().all(|id| check_id(id)))
    })
}
pub(super) fn store_protects(state: &Store, session_id: &str) -> bool {
    state.values().any(|entries| {
        entries.contains_key(session_id)
            || entries.values().any(|parents| parents.iter().any(|parent| parent == session_id))
    })
}
/// Matches TS `canonicalWorktreeIdentity(workspace.path)` hashed with SHA-256 hex.
pub(super) fn key_for_path(path: &FsPath) -> String {
    let normalized = crate::fs_util::node_path::Style::host().normalize(&path.to_string_lossy());
    let identity = if cfg!(windows) { normalized.to_lowercase() } else { normalized };
    format!("{:x}", Sha256::digest(identity.as_bytes()))
}
pub(super) fn key(workspace: &Workspace) -> String {
    key_for_path(&workspace.path)
}
fn parse_owner_value(raw: Option<&Value>) -> Result<Store, Status> {
    let Some(raw) = raw else {
        return Ok(Store::new());
    };
    let state: Store = serde_json::from_value(raw.clone()).map_err(|_| Status::SERVICE_UNAVAILABLE)?;
    if !valid_store(&state, any_session_id_ok) {
        return Err(Status::SERVICE_UNAVAILABLE);
    }
    Ok(state)
}
fn state_yaml_stamp(state_path: &FsPath) -> Result<String, ()> {
    let link = match std::fs::symlink_metadata(state_path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok("missing".into()),
        Err(_) => return Err(()),
    };
    let meta = if link.file_type().is_symlink() { std::fs::metadata(state_path).map_err(|_| ())? } else { link };
    let identity = crate::fs_util::host_identity(state_path).map_err(|_| ())?;
    let modified =
        meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos());
    let created = meta.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos());
    Ok(format!("{identity}:{}:{:?}:{:?}", meta.len(), modified, created))
}
/// Reads `sessionFavorites` authoritatively from `state.yaml` with a before/after file stamp check.
/// Returns `Ok(None)` when `state.yaml` is missing or has no `sessionFavorites` key.
fn read_state_yaml(state_path: &FsPath) -> Result<Option<Store>, Status> {
    let before = state_yaml_stamp(state_path).map_err(|_| Status::SERVICE_UNAVAILABLE)?;
    if before == "missing" {
        return Ok(None);
    }
    let doc = crate::settings::document::read(state_path).map_err(|_| Status::SERVICE_UNAVAILABLE)?;
    let parsed = match doc.get(OWNER) {
        None => None,
        Some(raw) => Some(parse_owner_value(Some(raw))?),
    };
    if state_yaml_stamp(state_path).ok().as_deref() != Some(before.as_str()) {
        return Err(Status::SERVICE_UNAVAILABLE);
    }
    Ok(parsed)
}
fn read_legacy_json(path: &FsPath) -> Result<Option<(Store, bool)>, Status> {
    let is_symlink = match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Status::SERVICE_UNAVAILABLE),
        Ok(meta) if meta.file_type().is_symlink() => {
            if std::fs::metadata(path).is_err() {
                return Err(Status::SERVICE_UNAVAILABLE);
            }
            true
        }
        Ok(_) => false,
    };
    let data = storage::read_bounded(path, json!({}), MAX_FILE).map_err(|_| Status::SERVICE_UNAVAILABLE)?;
    let state: Store = serde_json::from_value(data).map_err(|_| Status::SERVICE_UNAVAILABLE)?;
    if !valid_store(&state, any_session_id_ok) {
        return Err(Status::SERVICE_UNAVAILABLE);
    }
    Ok(Some((state, is_symlink)))
}
pub(super) fn read(app: &App) -> Result<Snapshot, Status> {
    let _guard = SNAPSHOT_LOCK.lock().unwrap();
    let records = read_store(app)?;
    Ok(Snapshot { records, revision: app.favorite_revision.load(Relaxed) })
}
fn read_store(app: &App) -> Result<Store, Status> {
    if let Some(state) = read_state_yaml(&app.settings.location.state)? {
        return Ok(state);
    }
    let legacy_path = app.data.join(LEGACY_FILE);
    let Some((legacy, is_symlink)) = read_legacy_json(&legacy_path)? else {
        return Ok(Store::new());
    };
    if legacy.is_empty() {
        if !is_symlink {
            let _ = std::fs::remove_file(&legacy_path);
        }
        return Ok(legacy);
    }
    let patch = json!(legacy);
    match app.settings.patch_checked_committed(
        Kind::State,
        OWNER,
        &patch,
        &[],
        |before, after| {
            // Never overwrite `sessionFavorites` that appeared concurrently (e.g. written by TS).
            if before.contains_key(OWNER) {
                return Err(Failure::Conflict);
            }
            if after.get(OWNER).is_some_and(|v| v.to_string().len() > MAX_FILE) {
                return Err(Failure::Conflict);
            }
            Ok(())
        },
        |_, _| {
            app.favorite_revision.fetch_add(1, Relaxed);
        },
    ) {
        Ok((saved, _)) => {
            if !is_symlink {
                let _ = std::fs::remove_file(&legacy_path);
            }
            parse_owner_value(Some(&saved))
        }
        Err(Failure::Conflict) => {
            // Another writer populated `sessionFavorites` in `state.yaml`; prefer it without overwriting.
            Ok(read_state_yaml(&app.settings.location.state)?.unwrap_or_default())
        }
        Err(_) => Err(Status::SERVICE_UNAVAILABLE),
    }
}
pub(super) fn patch_favorites(
    app: &App,
    patch: Value,
    mut check_before: impl FnMut(&Store) -> Result<(), Failure>,
) -> Result<Snapshot, Status> {
    let _guard = SNAPSHOT_LOCK.lock().unwrap();
    let saved = crate::settings::patch_owner_checked(
        app,
        Kind::State,
        OWNER,
        patch,
        |before: &Doc, after: &Doc| {
            let current = parse_owner_value(before.get(OWNER)).map_err(|_| Failure::Unreadable)?;
            check_before(&current)?;
            if after.get(OWNER).is_some_and(|v| v.to_string().len() > MAX_FILE) {
                return Err(Failure::Conflict);
            }
            Ok(())
        },
        || {
            app.favorite_revision.fetch_add(1, Relaxed);
        },
    )
    .map_err(|failure| match failure {
        Failure::Conflict => Status::CONFLICT,
        _ => Status::SERVICE_UNAVAILABLE,
    })?;
    let records = parse_owner_value(Some(&saved))?;
    Ok(Snapshot { records, revision: app.favorite_revision.load(Relaxed) })
}
