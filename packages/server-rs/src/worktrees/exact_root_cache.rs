//! Short-lived root checkout proof cache for `exact_root_supported` when the full
//! worktree HTTP inventory has not yet been warmed (e.g. root-checkout prompts).
use std::{
    collections::HashMap,
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
    time::{Duration, Instant, SystemTime},
};
use uuid::Uuid;

use crate::{App, Workspace, opencode::Endpoint};

const TTL: Duration = Duration::from_secs(10);
const MAX_ENTRIES: usize = 64;
const MAX_MARKER_BYTES: u64 = 4096;

const DISCOVERY_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_COMMON_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_CEILING_DIRECTORIES",
    "GIT_DISCOVERY_ACROSS_FILESYSTEM",
    "GIT_OBJECT_DIRECTORY",
];

#[derive(Clone, PartialEq, Eq)]
struct MetaStamp {
    modified: SystemTime,
    len: u64,
    #[cfg(unix)]
    extra: (u64, u64, i64, i64),
    #[cfg(not(unix))]
    extra: (u64, u64, u32),
}

#[derive(Clone)]
enum GitMarkerStamp {
    Main {
        admin: PathBuf,
        admin_id: String,
        config: Option<MetaStamp>,
        worktree_config: Option<MetaStamp>,
    },
    Linked {
        gitfile: PathBuf,
        gitfile_bytes: Vec<u8>,
        admin: PathBuf,
        admin_id: String,
        gitdir_bytes: Vec<u8>,
        commondir_bytes: Vec<u8>,
        common: PathBuf,
        common_id: String,
        config: Option<MetaStamp>,
        worktree_config: Option<MetaStamp>,
    },
}

#[derive(Clone)]
struct RootProofStamp {
    opened: PathBuf,
    opened_id: String,
    checkout_root: PathBuf,
    root_id: String,
    marker: GitMarkerStamp,
}

#[derive(Clone)]
struct CachedExactRoot {
    path: PathBuf,
    native_dir: String,
    scope: PathBuf,
    endpoint: Weak<Endpoint>,
    revision: u64,
    at: Instant,
    last_used: u64,
    stamp: RootProofStamp,
}

#[derive(Default)]
struct Cache {
    clock: u64,
    entries: HashMap<Uuid, CachedExactRoot>,
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Cache::default()))
}

fn has_discovery_env() -> bool {
    DISCOVERY_ENV.iter().any(|key| std::env::var_os(key).is_some())
}

fn meta_stamp(path: &Path) -> Option<Option<MetaStamp>> {
    match fs::symlink_metadata(path) {
        Err(err) if err.kind() == ErrorKind::NotFound => Some(None),
        Err(_) => None,
        Ok(meta) => {
            let modified = meta.modified().ok()?;
            #[cfg(unix)]
            let extra = {
                use std::os::unix::fs::MetadataExt;
                (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec())
            };
            #[cfg(not(unix))]
            let extra = {
                use std::os::windows::fs::MetadataExt;
                (meta.last_write_time(), meta.creation_time(), meta.file_attributes())
            };
            Some(Some(MetaStamp { modified, len: meta.len(), extra }))
        }
    }
}

fn read_small(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_MARKER_BYTES {
        return None;
    }
    let mut file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.by_ref().take(MAX_MARKER_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_MARKER_BYTES).then_some(bytes)
}

fn intermediate_markers_absent(opened: &Path, root: &Path) -> bool {
    let mut cur = opened;
    while cur != root {
        for name in [".git", "HEAD", "commondir"] {
            if !fs::symlink_metadata(cur.join(name)).is_err_and(|e| e.kind() == ErrorKind::NotFound) {
                return false;
            }
        }
        let Some(parent) = cur.parent() else { return false };
        if parent == cur {
            return false;
        }
        cur = parent;
    }
    true
}

impl RootProofStamp {
    fn capture(opened: &Path) -> Option<Self> {
        if has_discovery_env() {
            return None;
        }
        if dunce::canonicalize(opened).ok().as_deref() != Some(opened) {
            return None;
        }
        let opened_id = crate::files::directory_identity(opened).ok()?;
        let mut cur = opened;
        let checkout_root = loop {
            let dot_git = cur.join(".git");
            match fs::symlink_metadata(&dot_git) {
                Ok(_) => break cur.to_path_buf(),
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    for name in ["HEAD", "commondir"] {
                        if !fs::symlink_metadata(cur.join(name)).is_err_and(|err| err.kind() == ErrorKind::NotFound) {
                            return None;
                        }
                    }
                    let parent = cur.parent()?;
                    if parent == cur {
                        return None;
                    }
                    cur = parent;
                }
                Err(_) => return None,
            }
        };
        let root_id = crate::files::directory_identity(&checkout_root).ok()?;
        let dot_git = checkout_root.join(".git");
        let meta = fs::symlink_metadata(&dot_git).ok()?;
        let marker = if meta.is_dir() {
            if !fs::symlink_metadata(dot_git.join("commondir")).is_err_and(|e| e.kind() == ErrorKind::NotFound) {
                return None;
            }
            let admin_id = crate::files::directory_identity(&dot_git).ok()?;
            let config = meta_stamp(&dot_git.join("config"))?;
            let worktree_config = meta_stamp(&dot_git.join("config.worktree"))?;
            GitMarkerStamp::Main { admin: dot_git, admin_id, config, worktree_config }
        } else if meta.is_file() {
            let gitfile_bytes = read_small(&dot_git)?;
            let text = std::str::from_utf8(&gitfile_bytes).ok()?;
            let raw_dir = text.lines().find_map(|line| line.strip_prefix("gitdir:"))?.trim();
            let admin_raw = Path::new(raw_dir);
            let admin = dunce::canonicalize(if admin_raw.is_absolute() {
                admin_raw.to_path_buf()
            } else {
                checkout_root.join(admin_raw)
            })
            .ok()?;
            let admin_id = crate::files::directory_identity(&admin).ok()?;
            let gitdir_bytes = read_small(&admin.join("gitdir"))?;
            let commondir_bytes = read_small(&admin.join("commondir"))?;
            let common_rel = std::str::from_utf8(&commondir_bytes).ok()?.trim();
            let common_raw = Path::new(common_rel);
            let common = dunce::canonicalize(if common_raw.is_absolute() {
                common_raw.to_path_buf()
            } else {
                admin.join(common_raw)
            })
            .ok()?;
            let common_id = crate::files::directory_identity(&common).ok()?;
            let config = meta_stamp(&common.join("config"))?;
            let worktree_config = meta_stamp(&admin.join("config.worktree"))?;
            GitMarkerStamp::Linked {
                gitfile: dot_git,
                gitfile_bytes,
                admin,
                admin_id,
                gitdir_bytes,
                commondir_bytes,
                common,
                common_id,
                config,
                worktree_config,
            }
        } else {
            return None;
        };
        Some(Self { opened: opened.to_path_buf(), opened_id, checkout_root, root_id, marker })
    }

    fn live(&self) -> bool {
        if has_discovery_env() {
            return false;
        }
        if dunce::canonicalize(&self.opened).ok().as_deref() != Some(self.opened.as_path()) {
            return false;
        }
        if crate::files::directory_identity(&self.opened).ok().as_deref() != Some(self.opened_id.as_str()) {
            return false;
        }
        if !intermediate_markers_absent(&self.opened, &self.checkout_root) {
            return false;
        }
        if crate::files::directory_identity(&self.checkout_root).ok().as_deref() != Some(self.root_id.as_str()) {
            return false;
        }
        match &self.marker {
            GitMarkerStamp::Main { admin, admin_id, config, worktree_config } => {
                crate::files::directory_identity(admin).ok().as_deref() == Some(admin_id.as_str())
                    && fs::symlink_metadata(admin.join("commondir")).is_err_and(|e| e.kind() == ErrorKind::NotFound)
                    && meta_stamp(&admin.join("config")).as_ref() == Some(config)
                    && meta_stamp(&admin.join("config.worktree")).as_ref() == Some(worktree_config)
            }
            GitMarkerStamp::Linked {
                gitfile,
                gitfile_bytes,
                admin,
                admin_id,
                gitdir_bytes,
                commondir_bytes,
                common,
                common_id,
                config,
                worktree_config,
            } => {
                read_small(gitfile).as_ref() == Some(gitfile_bytes)
                    && crate::files::directory_identity(admin).ok().as_deref() == Some(admin_id.as_str())
                    && read_small(&admin.join("gitdir")).as_ref() == Some(gitdir_bytes)
                    && read_small(&admin.join("commondir")).as_ref() == Some(commondir_bytes)
                    && crate::files::directory_identity(common).ok().as_deref() == Some(common_id.as_str())
                    && meta_stamp(&common.join("config")).as_ref() == Some(config)
                    && meta_stamp(&admin.join("config.worktree")).as_ref() == Some(worktree_config)
            }
        }
    }
}

pub(super) async fn is_warm(app: &App, workspace: &Workspace) -> bool {
    if has_discovery_env() {
        return false;
    }
    let Some(native_dir) = workspace.location["directory"].as_str() else {
        return false;
    };
    let revision = super::inventory_revision(app);
    let stamp = {
        let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
        guard.clock = guard.clock.wrapping_add(1);
        let tick = guard.clock;
        let Some(entry) = guard.entries.get_mut(&workspace.id) else {
            return false;
        };
        let valid = entry.at.elapsed() < TTL
            && entry.revision == revision
            && entry.path == workspace.path
            && entry.native_dir == native_dir
            && entry.scope == app.scope
            && entry.endpoint.upgrade().is_some_and(|ep| app.native.current(&ep));
        if !valid {
            guard.entries.remove(&workspace.id);
            return false;
        }
        entry.last_used = tick;
        entry.stamp.clone()
    };
    let live = tokio::task::spawn_blocking(move || stamp.live()).await.unwrap_or(false);
    if !live {
        cache().lock().unwrap_or_else(|e| e.into_inner()).entries.remove(&workspace.id);
    }
    live
}

pub(super) async fn store(app: &App, workspace: &Workspace, endpoint: &Arc<Endpoint>, revision: u64) {
    if has_discovery_env() || super::inventory_revision(app) != revision || !app.native.current(endpoint) {
        return;
    }
    let Some(native_dir) = workspace.location["directory"].as_str().map(str::to_owned) else {
        return;
    };
    let opened = workspace.path.clone();
    let Some(stamp) = tokio::task::spawn_blocking(move || RootProofStamp::capture(&opened)).await.ok().flatten() else {
        return;
    };
    if super::inventory_revision(app) != revision || !app.native.current(endpoint) {
        return;
    }
    let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.entries.retain(|_, entry| entry.at.elapsed() < TTL && entry.endpoint.strong_count() > 0);
    if !guard.entries.contains_key(&workspace.id) && guard.entries.len() >= MAX_ENTRIES {
        if let Some(oldest) = guard.entries.iter().min_by_key(|(_, entry)| entry.last_used).map(|(key, _)| *key) {
            guard.entries.remove(&oldest);
        }
    }
    guard.clock = guard.clock.wrapping_add(1);
    let tick = guard.clock;
    guard.entries.insert(
        workspace.id,
        CachedExactRoot {
            path: workspace.path.clone(),
            native_dir,
            scope: app.scope.clone(),
            endpoint: Arc::downgrade(endpoint),
            revision,
            at: Instant::now(),
            last_used: tick,
            stamp,
        },
    );
}
