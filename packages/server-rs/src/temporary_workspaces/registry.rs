use std::{
    collections::{BTreeMap, HashMap},
    ffi::{OsStr, OsString},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
};

use axum::http::StatusCode as Status;
use cap_std::fs::Dir;
use serde_json::{Value, json};

use super::{emit_changed, fs_ops};
use crate::{
    App, Error, error,
    fs_util::{node_path::Style, paths},
};

struct RegistryState {
    /// Keyed by `host_identity(folder)` -> canonical folder path string.
    folders: HashMap<String, String>,
    /// Physical directory identity `(dev, ino)` captured when each folder was created or loaded,
    /// preventing deletion if an external process swaps another directory into the same name.
    identities: HashMap<String, fs_ops::DirIdentity>,
    /// Preserves insertion order for deterministic listing.
    order: Vec<String>,
}

impl RegistryState {
    fn list(&self) -> Vec<String> {
        self.order.iter().filter_map(|key| self.folders.get(key).cloned()).collect()
    }
    fn disk_identities(&self) -> BTreeMap<String, fs_ops::DirIdentity> {
        self.order.iter().filter_map(|key| Some((self.folders.get(key)?.clone(), *self.identities.get(key)?))).collect()
    }
    fn insert(&mut self, key: String, folder: String, identity: Option<fs_ops::DirIdentity>) {
        if self.folders.insert(key.clone(), folder).is_none() {
            self.order.push(key.clone());
        }
        if let Some(id) = identity {
            self.identities.insert(key, id);
        }
    }
    fn remove(&mut self, key: &str) -> bool {
        self.identities.remove(key);
        if self.folders.remove(key).is_some() {
            self.order.retain(|k| k != key);
            true
        } else {
            false
        }
    }
}

pub struct TemporaryFolderRegistry {
    pub(super) root: PathBuf,
    root_identity: String,
    pub(super) scope: PathBuf,
    /// Pinned OS handle to `scope` when running in restricted workspace-root mode, used to confirm
    /// `root_dir` and `file_dir` remain on the same mount as `scope`.
    scope_dir: Option<Arc<Dir>>,
    /// Pinned OS directory handle to `root`, verified on the open handle at startup and before
    /// mutations: every folder create, inspect and remove runs strictly relative to this handle
    /// without re-resolving ancestor paths or following symlinks/junctions.
    pub(super) root_dir: Arc<Dir>,
    /// Pinned OS directory handle to the parent directory of `temporary-workspaces.json`, verified
    /// under `scope` at startup and before persistence so registry writes never leave `scope`.
    file_dir: Arc<Dir>,
    file_dir_path: PathBuf,
    file_name: OsString,
    /// Sidecar file next to `file_name` storing physical folder identities (`dev`/`ino`), kept
    /// separate from `temporary-workspaces.json` so TypeScript server writes never erase Rust's
    /// persisted identity proofs during Rust -> TS -> Rust round-trips.
    identities_file_name: OsString,
    state: Arc<Mutex<RegistryState>>,
    /// Serializes disk persistence, in-memory updates, and `workspace.temporaryChanged` SSE
    /// publication so concurrent mutations never publish out-of-order snapshots.
    write: Arc<Mutex<()>>,
}

impl TemporaryFolderRegistry {
    /// Opens the registry, creating `root`, verifying its open handle under `scope`, and pruning
    /// missing, cross-mount, identity-mismatched, or non-direct-child entries.
    pub fn open(root: PathBuf, file: PathBuf, scope: &Path) -> Result<Self, String> {
        if !paths::under(scope, &root) {
            return Err("Temporary workspaces root is outside authorized workspace scope".into());
        }
        let Some(file_parent) = file.parent() else {
            return Err("Temporary workspaces registry file must have a parent directory".into());
        };
        let Some(file_name) = file.file_name().map(OsStr::to_os_string) else {
            return Err("Temporary workspaces registry file must have a file name".into());
        };
        if !paths::under(scope, file_parent) {
            return Err("Temporary workspaces registry file is outside authorized workspace scope".into());
        }
        let identities_file_name = OsString::from(format!("{}.identities", file_name.to_string_lossy()));
        let scope_dir =
            if scope.as_os_str().is_empty() { None } else { Some(Arc::new(fs_ops::open_verified_scope(scope)?)) };
        let (file_dir_path, file_dir) = fs_ops::ensure_verified_root(file_parent, scope)?;
        let (canonical_root, root_dir) = fs_ops::ensure_verified_root(&root, scope)?;
        if let Some(scope_handle) = &scope_dir {
            fs_ops::ensure_same_mount(scope_handle, &file_dir)
                .map_err(|e| format!("Temporary workspaces registry crosses mount boundary: {e}"))?;
            fs_ops::ensure_same_mount(scope_handle, &root_dir)
                .map_err(|e| format!("Temporary workspaces root crosses mount boundary: {e}"))?;
        }
        let root_identity = host_identity(&canonical_root.to_string_lossy());
        let (entries, existed) = read_entries(&file_dir, &file_name)?;
        let (stored_identities, identities_existed) = read_identities(&file_dir, &identities_file_name)?;
        let mut state = RegistryState { folders: HashMap::new(), identities: HashMap::new(), order: Vec::new() };
        let mut pruned = false;
        let mut identities_dirty = false;
        for entry in entries {
            let Some(raw) = entry.as_str() else {
                pruned = true;
                continue;
            };
            let Some(name) = direct_child_name(&root_identity, raw) else {
                pruned = true;
                continue;
            };
            let Ok(child) = fs_ops::open_dir_nofollow(&root_dir, &name) else {
                pruned = true;
                continue;
            };
            if fs_ops::ensure_same_mount(&root_dir, &child).is_err() {
                pruned = true;
                continue;
            }
            let Ok(identity) = fs_ops::dir_identity(&child) else {
                pruned = true;
                continue;
            };
            let canonical_str = canonical_root.join(&name).to_string_lossy().into_owned();
            let key = host_identity(&canonical_str);
            if let Some(&expected_id) = stored_identities.get(&key) {
                // Refuse to adopt a folder whose physical identity changed while the server was stopped.
                if expected_id != identity {
                    pruned = true;
                    identities_dirty = true;
                    continue;
                }
            } else {
                identities_dirty = true;
            }
            if state.folders.contains_key(&key) {
                pruned = true;
                continue;
            }
            if canonical_str != raw {
                pruned = true;
            }
            state.insert(key, canonical_str, Some(identity));
        }
        if stored_identities.len() != state.identities.len() {
            identities_dirty = true;
        }
        if existed && pruned {
            fs_ops::verify_open_root_handle(&file_dir, &file_dir_path, scope)?;
            write_entries(&file_dir, &file_name, &state.list())?;
        }
        if identities_dirty || (identities_existed && pruned) {
            fs_ops::verify_open_root_handle(&file_dir, &file_dir_path, scope)?;
            write_identities(&file_dir, &identities_file_name, &state.disk_identities())?;
        }
        Ok(Self {
            root: canonical_root,
            root_identity,
            scope: scope.to_path_buf(),
            scope_dir,
            root_dir: Arc::new(root_dir),
            file_dir: Arc::new(file_dir),
            file_dir_path,
            file_name,
            identities_file_name,
            state: Arc::new(Mutex::new(state)),
            write: Arc::new(Mutex::new(())),
        })
    }

    pub(super) fn verify_root(&self) -> Result<(), Error> {
        fs_ops::verify_open_root_handle(&self.root_dir, &self.root, &self.scope)
            .map_err(|e| error(Status::INTERNAL_SERVER_ERROR, &e))?;
        if let Some(scope_handle) = &self.scope_dir {
            fs_ops::ensure_same_mount(scope_handle, &self.root_dir)
                .map_err(|e| error(Status::INTERNAL_SERVER_ERROR, &e.to_string()))?;
        }
        Ok(())
    }

    fn verify_file_dir(&self) -> Result<(), Error> {
        fs_ops::verify_open_root_handle(&self.file_dir, &self.file_dir_path, &self.scope)
            .map_err(|e| error(Status::INTERNAL_SERVER_ERROR, &e))?;
        if let Some(scope_handle) = &self.scope_dir {
            fs_ops::ensure_same_mount(scope_handle, &self.file_dir)
                .map_err(|e| error(Status::INTERNAL_SERVER_ERROR, &e.to_string()))?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn list(&self) -> Vec<String> {
        let mut folders = self.state.lock().unwrap().list();
        folders.retain(|folder| self.has(Path::new(folder)));
        folders
    }

    pub fn has(&self, folder: &Path) -> bool {
        let raw = folder.to_string_lossy();
        let Some(name) = self.child_name(&raw) else { return false };
        let Some(identity) = self.identity_of(&raw) else { return false };
        matches!(self.verified_child(&name, Some(identity)), Ok(Some(_)))
    }

    /// Verify the live path and identity through the pinned root. A missing child is already gone.
    pub(super) fn verified_child(
        &self,
        name: &OsStr,
        expected: Option<fs_ops::DirIdentity>,
    ) -> Result<Option<(Dir, fs_ops::DirIdentity)>, Error> {
        self.verify_root()?;
        let changed = || error(Status::CONFLICT, "Temporary workspace folder identity changed");
        let child = match fs_ops::open_dir_nofollow(&self.root_dir, name) {
            Ok(child) => child,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) if fs_ops::is_not_physical_dir(&err) => return Err(changed()),
            Err(err) => {
                return Err(error(
                    Status::INTERNAL_SERVER_ERROR,
                    &format!("Failed to inspect temporary folder: {err}"),
                ));
            }
        };
        fs_ops::verify_open_root_handle(&child, &self.root.join(name), &self.scope).map_err(|_| changed())?;
        fs_ops::ensure_same_mount(&self.root_dir, &child).map_err(|_| changed())?;
        let actual = fs_ops::dir_identity(&child)
            .map_err(|e| error(Status::INTERNAL_SERVER_ERROR, &format!("Failed to stat temporary folder: {e}")))?;
        if expected.is_some_and(|id| id != actual) {
            return Err(changed());
        }
        Ok(Some((child, actual)))
    }

    pub fn lookup(&self, folder: &str) -> Option<String> {
        direct_child_name(&self.root_identity, folder)?;
        let key = host_identity(folder);
        self.state.lock().unwrap().folders.get(&key).cloned()
    }

    pub(super) fn child_name(&self, folder: &str) -> Option<OsString> {
        direct_child_name(&self.root_identity, folder)
    }

    pub(super) fn identity_of(&self, folder: &str) -> Option<fs_ops::DirIdentity> {
        let key = host_identity(folder);
        self.state.lock().unwrap().identities.get(&key).copied()
    }

    /// Serialized disk write + in-memory commit + ordered SSE publish under `self.write`.
    pub(super) fn add_and_emit(&self, app: &App, folder: String, identity: fs_ops::DirIdentity) -> Result<(), Error> {
        if direct_child_name(&self.root_identity, &folder).is_none() {
            return Err(error(Status::INTERNAL_SERVER_ERROR, "Folder is outside the temporary workspaces root"));
        }
        let _write = self.write.lock().unwrap();
        let key = host_identity(&folder);
        let (next, next_identities) = {
            let st = self.state.lock().unwrap();
            let mut list = st.list();
            let mut ids = st.disk_identities();
            if !st.folders.contains_key(&key) {
                list.push(folder.clone());
            }
            ids.insert(folder.clone(), identity);
            (list, ids)
        };
        self.verify_file_dir()?;
        // Crash-safe order on add: persist identity proof before publishing the folder entry.
        write_identities(&self.file_dir, &self.identities_file_name, &next_identities)
            .map_err(|e| error(Status::INTERNAL_SERVER_ERROR, &e))?;
        write_entries(&self.file_dir, &self.file_name, &next).map_err(|e| error(Status::INTERNAL_SERVER_ERROR, &e))?;
        self.state.lock().unwrap().insert(key, folder, Some(identity));
        emit_changed(app, self.list());
        Ok(())
    }

    /// Serialized disk write + in-memory removal + optional callback + ordered SSE publish under `self.write`.
    pub(super) fn delete_and_emit(&self, app: &App, folder: &str, after_commit: impl FnOnce()) -> Result<(), Error> {
        let _write = self.write.lock().unwrap();
        let key = host_identity(folder);
        let (present, next, next_identities) = {
            let st = self.state.lock().unwrap();
            let present = st.folders.contains_key(&key);
            let next: Vec<String> =
                st.order.iter().filter(|k| k.as_str() != key).filter_map(|k| st.folders.get(k).cloned()).collect();
            let next_identities: BTreeMap<String, fs_ops::DirIdentity> = st
                .order
                .iter()
                .filter(|k| k.as_str() != key)
                .filter_map(|k| Some((st.folders.get(k)?.clone(), *st.identities.get(k)?)))
                .collect();
            (present, next, next_identities)
        };
        if present {
            self.verify_file_dir()?;
            // Crash-safe order on delete: remove the folder entry on disk and in memory first, then
            // prune the sidecar best-effort (any leftover sidecar entry is pruned on next open/write)
            // so a second-write error can never leave disk and in-memory state out of sync.
            write_entries(&self.file_dir, &self.file_name, &next)
                .map_err(|e| error(Status::INTERNAL_SERVER_ERROR, &e))?;
            {
                let mut st = self.state.lock().unwrap();
                st.remove(&key);
            }
            let _ = write_identities(&self.file_dir, &self.identities_file_name, &next_identities);
        }
        after_commit();
        emit_changed(app, self.list());
        Ok(())
    }
}

fn read_entries(file_dir: &Dir, file_name: &OsStr) -> Result<(Vec<Value>, bool), String> {
    let raw = match fs_ops::read_file_anchored(file_dir, file_name) {
        Ok(Some(text)) => text,
        Ok(None) => return Ok((Vec::new(), false)),
        Err(err) => return Err(format!("Failed to read temporary workspaces registry: {err}")),
    };
    let parsed: Value =
        serde_json::from_str(&raw).map_err(|e| format!("Invalid temporary workspaces registry: {e}"))?;
    let folders = parsed.get("folders").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok((folders, true))
}

fn write_entries(file_dir: &Dir, file_name: &OsStr, folders: &[String]) -> Result<(), String> {
    let body = serde_json::to_string_pretty(&json!({ "folders": folders }))
        .map_err(|e| format!("Failed to encode registry: {e}"))?;
    fs_ops::write_file_atomic_anchored(file_dir, file_name, body.as_bytes())
        .map_err(|e| format!("Failed to persist temporary registry: {e}"))
}

fn read_identities(file_dir: &Dir, file_name: &OsStr) -> Result<(HashMap<String, fs_ops::DirIdentity>, bool), String> {
    let raw = match fs_ops::read_file_anchored(file_dir, file_name) {
        Ok(Some(text)) => text,
        Ok(None) => return Ok((HashMap::new(), false)),
        Err(err) => return Err(format!("Failed to read temporary workspaces identities: {err}")),
    };
    let parsed: Value =
        serde_json::from_str(&raw).map_err(|e| format!("Invalid temporary workspaces identities: {e}"))?;
    let Some(map) = parsed.get("identities").and_then(Value::as_object) else {
        return Err("Invalid temporary workspaces identities: expected object".into());
    };
    let mut out = HashMap::with_capacity(map.len());
    for (raw_folder, raw_id) in map {
        let id = serde_json::from_value::<fs_ops::DirIdentity>(raw_id.clone())
            .map_err(|e| format!("Invalid temporary workspace identity entry: {e}"))?;
        out.insert(host_identity(raw_folder), id);
    }
    Ok((out, true))
}

fn write_identities(
    file_dir: &Dir,
    file_name: &OsStr,
    identities: &BTreeMap<String, fs_ops::DirIdentity>,
) -> Result<(), String> {
    let body = serde_json::to_string_pretty(&json!({ "identities": identities }))
        .map_err(|e| format!("Failed to encode temporary workspaces identities: {e}"))?;
    fs_ops::write_file_atomic_anchored(file_dir, file_name, body.as_bytes())
        .map_err(|e| format!("Failed to persist temporary workspaces identities: {e}"))
}

fn trim_trailing_separators(path: &str) -> &str {
    if cfg!(windows) { path.trim_end_matches(['\\', '/']) } else { path.trim_end_matches('/') }
}

pub(super) fn host_identity(folder: &str) -> String {
    let normalized = Style::host().normalize(folder);
    let trimmed = if normalized.len() > 1 {
        let stripped = trim_trailing_separators(&normalized);
        if stripped.is_empty() { "/" } else { stripped }
    } else {
        normalized.as_str()
    };
    if cfg!(windows) { trimmed.to_lowercase() } else { trimmed.to_owned() }
}

/// Validates that `folder` is a direct child of `root_identity` and returns its single normal
/// path component name for handle-anchored operations against `root_dir`.
fn direct_child_name(root_identity: &str, folder: &str) -> Option<OsString> {
    if !paths::local_absolute(folder) {
        return None;
    }
    let normalized = Style::host().normalize(folder);
    let trimmed = trim_trailing_separators(&normalized);
    if trimmed.is_empty() || host_identity(trimmed) == root_identity {
        return None;
    }
    let path = Path::new(trimmed);
    let parent = path.parent()?;
    if host_identity(&parent.to_string_lossy()) != root_identity {
        return None;
    }
    let name = path.file_name()?;
    let mut comps = Path::new(name).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(seg)), None) if !seg.is_empty() => Some(seg.to_os_string()),
        _ => None,
    }
}

pub(super) fn within(root: &str, candidate: &str) -> bool {
    let root_id = host_identity(root);
    let cand_id = host_identity(candidate);
    if cand_id == root_id {
        return true;
    }
    let sep = if cfg!(windows) { '\\' } else { '/' };
    let prefix = if root_id.ends_with(sep) { root_id } else { format!("{root_id}{sep}") };
    cand_id.starts_with(&prefix)
}

pub(super) fn folder_lock_key(folder: &str) -> String {
    format!("temporary:{}", host_identity(folder))
}
