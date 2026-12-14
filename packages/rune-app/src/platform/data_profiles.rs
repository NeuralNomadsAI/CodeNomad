//! Desktop data-profile discovery, next-launch selection and safe cleanup
//! mirroring `dev-docs/DESKTOP_DATA_PROFILES.md`.
#[cfg(not(mobile))]
pub(crate) mod presence;
mod selection;
mod transition;

use codenomad_desktop_webview::{
    DEFAULT_PROFILE_KEY, DEFAULT_PROFILE_NAME, TAURI_STABLE_IDENTIFIER, parse_profile_name,
};
use selection::Selection;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_SCOPE_ENTRIES: usize = 512;
const MAX_SIZE_ENTRIES: usize = 20_000;
const MAX_SIZE_DEPTH: usize = 32;

const LOCK_FILES: [&str; 4] = [
    "client-state.primary.lock",
    "client-state.registration.lock",
    "lockfile",
    "SingletonLock",
];
const MARKER_PREFIXES: [&str; 2] = [".codenomad.running.", "client-state.running."];
#[cfg(not(mobile))]
pub(crate) const AUTOMATION_PROFILE: &str = "RUNE_AUTOMATION_PROFILE";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProfileStatus {
    Available,
    InUse,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CurrentProfileInfo {
    pub name: String,
    pub size_bytes: u64,
    pub size_complete: bool,
    pub created_at_ms: Option<u64>,
    pub last_used_at_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OtherProfileInfo {
    pub id: String,
    pub name: String,
    pub scope_dir_name: Option<String>,
    pub is_default: bool,
    pub selectable: bool,
    pub status: ProfileStatus,
    pub size_bytes: u64,
    pub size_complete: bool,
    pub created_at_ms: Option<u64>,
    pub last_used_at_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProfileListing {
    pub current: CurrentProfileInfo,
    pub next_launch: Option<String>,
    pub pinned: bool,
    pub profiles: Vec<OtherProfileInfo>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChooseOutcome {
    Updated,
    Pinned,
    Invalid,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeleteOutcome {
    Deleted,
    InUse,
    Missing,
    Failed,
}

pub(crate) fn display_key(key: &str) -> &str {
    if key == DEFAULT_PROFILE_KEY {
        DEFAULT_PROFILE_NAME
    } else {
        key
    }
}

pub(crate) fn normalize_profile_input(raw: &str) -> Option<String> {
    let key = parse_profile_name(raw).ok()?;
    Some(display_key(&key).to_owned())
}

pub(crate) struct ActiveProfile {
    pub(crate) key: String,
    pinned: bool,
    selection: Selection,
    roots: Roots,
    pub(crate) home: PathBuf,
    pub(crate) config_file: PathBuf,
    #[cfg(not(mobile))]
    local_data: PathBuf,
}

impl ActiveProfile {
    pub(crate) fn config_identity(&self) -> &str {
        &self.selection.config_identity
    }

    pub(crate) fn default_identity(&self) -> &str {
        &self.selection.default_identity
    }

    pub(crate) fn scope_dir(&self) -> Option<String> {
        self.selection.scope_dir(&self.key)
    }

    #[cfg(not(mobile))]
    pub(crate) fn automation_key(&self) -> Option<&str> {
        (!self.pinned).then_some(&self.key)
    }

    #[cfg(not(test))]
    pub(crate) fn scoped_client_state(&self) -> Option<PathBuf> {
        Some(
            self.roots
                .electron_base
                .join("scopes")
                .join(self.scope_dir()?)
                .join("client-state/client-state.json"),
        )
    }

    #[cfg(all(not(test), not(mobile)))]
    pub(crate) fn tauri_client_state_sources(&self) -> Vec<PathBuf> {
        if self.key.starts_with("trial-") || self.key.starts_with("compare-") {
            return Vec::new();
        }
        match self.scoped_client_state() {
            Some(path) => vec![path],
            None => self.selection.default_state_files.to_vec(),
        }
    }

    #[cfg(not(test))]
    pub(crate) fn visit_solid_state_files(&self, mut visit: impl FnMut(&[u8])) {
        if self.key.starts_with("trial-") || self.key.starts_with("compare-") {
            return;
        }
        let paths = if let Some(scope) = self.scope_dir() {
            let root = self.roots.electron_base.join("scopes").join(scope);
            vec![
                root.join("client-state/client-state.json"),
                root.join("client-state.json"),
            ]
        } else {
            let mut paths = vec![
                self.home
                    .join(".codenomad/client-state/v3/client-state.json"),
            ];
            paths.extend(self.selection.default_state_files.iter().cloned());
            paths
        };
        for path in paths {
            if let Some((bytes, _)) = selection::read_bounded(&path, transition::STATE_LIMIT) {
                visit(&bytes);
            }
        }
    }

    #[cfg(not(mobile))]
    pub(crate) fn storage(
        &self,
        kind: codenomad_desktop_webview::ViewKind,
    ) -> codenomad_desktop_webview::ResolvedStorage {
        codenomad_desktop_webview::resolve_storage(
            &self.key,
            self.config_identity(),
            self.default_identity(),
            &self.local_data,
            kind,
        )
    }
}

/// Freeze the selected profile before the singleton, backend or any WebView opens.
pub(crate) fn active() -> Result<&'static ActiveProfile, &'static str> {
    static ACTIVE: OnceLock<Result<ActiveProfile, &'static str>> = OnceLock::new();
    ACTIVE
        .get_or_init(resolve_active)
        .as_ref()
        .map_err(|error| *error)
}

fn resolve_active() -> Result<ActiveProfile, &'static str> {
    let cwd = std::env::current_dir().map_err(|_| "Desktop working directory unavailable")?;
    let home = (if cfg!(windows) {
        std::env::home_dir()
    } else {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .or_else(std::env::home_dir)
    })
    .filter(|home| home.is_absolute())
    .ok_or("User home directory unavailable")?;
    let (electron_base, local_data, tauri_data_parent) = desktop_roots(&home);
    let config = super::setting("CLI_CONFIG");
    let config_file =
        codenomad_desktop_webview::storage::config_identity_path(config.as_deref(), &cwd, &home);
    let selection = Selection::new(
        config.as_deref(),
        &cwd,
        &home,
        electron_base.clone(),
        &tauri_data_parent,
    );
    #[cfg(not(mobile))]
    let restart_key = super::automation::has_valid_relaunch_handoff()
        .then(|| super::setting(AUTOMATION_PROFILE))
        .flatten()
        .or_else(|| {
            use super::storage::windows::Start;
            let args = std::env::args().skip(1).collect::<Vec<_>>();
            matches!(Start::from_args(&args), Some(Start::Restore { .. }))
                .then(|| super::setting("RUNE_RESTORE_PROFILE"))
                .flatten()
        });
    #[cfg(mobile)]
    let restart_key: Option<String> = None;
    let (key, pinned) = if let Some(key) = restart_key {
        (parse_profile_name(&key)?, false)
    } else {
        selection.resolve(
            super::setting("CODENOMAD_PROFILE").as_deref(),
            super::setting("CODENOMAD_UPDATE_CHANNEL").as_deref(),
            !cfg!(debug_assertions),
        )?
    };
    let roots = Roots {
        electron_base,
        webview_root: local_data.join(format!("{TAURI_STABLE_IDENTIFIER}-v2")),
        tauri_data_parent,
    };
    Ok(ActiveProfile {
        key,
        pinned,
        selection,
        roots,
        home,
        config_file,
        #[cfg(not(mobile))]
        local_data,
    })
}

const TAURI_SCOPE_PREFIX: &str = "ai.neuralnomads.codenomad.client.scope.s";

#[derive(Clone, Debug)]
struct Roots {
    electron_base: PathBuf,
    webview_root: PathBuf,
    tauri_data_parent: PathBuf,
}

impl Roots {
    fn rune_state_root(&self) -> PathBuf {
        self.webview_root.with_file_name("CodeNomad").join("rune")
    }
}

fn desktop_roots(home: &Path) -> (PathBuf, PathBuf, PathBuf) {
    desktop_roots_with(home, |name| std::env::var_os(name).map(PathBuf::from))
}

fn desktop_roots_with(
    home: &Path,
    #[cfg_attr(target_os = "macos", allow(unused_variables))] configured: impl Fn(
        &str,
    )
        -> Option<PathBuf>,
) -> (PathBuf, PathBuf, PathBuf) {
    #[cfg(target_os = "windows")]
    {
        let appdata = configured("APPDATA")
            .filter(|dir| dir.is_absolute())
            .unwrap_or_else(|| home.join("AppData/Roaming"));
        let local = configured("LOCALAPPDATA")
            .filter(|dir| dir.is_absolute())
            .unwrap_or_else(|| home.join("AppData/Local"));
        (appdata.join("CodeNomad"), local, appdata)
    }
    #[cfg(target_os = "macos")]
    {
        let app_support = home.join("Library/Application Support");
        (
            app_support.join("CodeNomad"),
            app_support.clone(),
            app_support,
        )
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let config_dir = configured("XDG_CONFIG_HOME")
            .filter(|dir| dir.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        let local = configured("XDG_DATA_HOME")
            .filter(|dir| dir.is_absolute())
            .unwrap_or_else(|| home.join(".local/share"));
        (config_dir.join("CodeNomad"), local.clone(), local)
    }
}

pub(crate) fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_type().is_symlink() || meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn system_time_ms(time: SystemTime) -> Option<u64> {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
}

fn matches_entry_name(expected: &str, actual: &str) -> bool {
    actual == expected
        || (cfg!(any(windows, target_os = "macos")) && actual.eq_ignore_ascii_case(expected))
}

fn measure_dir(root: &Path) -> (u64, bool, Option<u64>, Option<u64>) {
    measure_dir_excluding(root, None)
}

fn measure_dir_excluding(
    root: &Path,
    skip_top_child: Option<&str>,
) -> (u64, bool, Option<u64>, Option<u64>) {
    let meta = match fs::symlink_metadata(root) {
        Ok(meta) if linked(&meta) || !meta.is_dir() => return (0, false, None, None),
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return (0, true, None, None),
        Err(_) => return (0, false, None, None),
    };
    let mut created = if skip_top_child.is_none() {
        meta.created().ok().and_then(system_time_ms)
    } else {
        None
    };
    let mut last_used = if skip_top_child.is_none() {
        meta.modified().ok().and_then(system_time_ms)
    } else {
        None
    };
    let mut total: u64 = 0;
    let mut visited: usize = 0;
    let mut complete = true;
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > MAX_SIZE_DEPTH {
            complete = false;
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            complete = false;
            continue;
        };
        for entry in entries {
            visited += 1;
            if visited > MAX_SIZE_ENTRIES {
                complete = false;
                return (total, complete, created, last_used);
            }
            let Ok(entry) = entry else {
                complete = false;
                continue;
            };
            if depth == 0
                && skip_top_child.is_some_and(|skip| {
                    matches_entry_name(skip, &entry.file_name().to_string_lossy())
                })
            {
                continue;
            }
            let path = entry.path();
            let Ok(m) = fs::symlink_metadata(&path) else {
                complete = false;
                continue;
            };
            if linked(&m) {
                continue;
            }
            if skip_top_child.is_some()
                && let Some(c) = m.created().ok().and_then(system_time_ms)
            {
                created = Some(created.map_or(c, |prev| prev.min(c)));
            }
            if let Some(modified) = m.modified().ok().and_then(system_time_ms) {
                last_used = Some(last_used.map_or(modified, |prev| prev.max(modified)));
            }
            if m.is_dir() {
                stack.push((path, depth + 1));
            } else if m.is_file() {
                total = total.saturating_add(m.len());
            }
        }
    }
    (total, complete, created, last_used)
}

fn measure_default_rune_state(roots: &Roots) -> (u64, bool, Option<u64>, Option<u64>) {
    let codenomad_dir = roots.webview_root.with_file_name("CodeNomad");
    let rune_dir = codenomad_dir.join("rune");
    for ancestor in [&codenomad_dir, &rune_dir] {
        match fs::symlink_metadata(ancestor) {
            Ok(meta) if linked(&meta) || !meta.is_dir() => return (0, false, None, None),
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return (0, true, None, None);
            }
            Err(_) => return (0, false, None, None),
        }
    }
    measure_dir(&rune_dir.join("default"))
}

fn measure_default_profile(roots: &Roots) -> (u64, bool, Option<u64>, Option<u64>) {
    let (wv_sz, wv_comp, wv_cr, wv_lu) = measure_dir_excluding(&roots.webview_root, Some("scopes"));
    let (rune_sz, rune_comp, rune_cr, rune_lu) = measure_default_rune_state(roots);
    let created = match (wv_cr, rune_cr) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    let last_used = match (wv_lu, rune_lu) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    (
        wv_sz.saturating_add(rune_sz),
        wv_comp && rune_comp,
        created,
        last_used,
    )
}

fn combine_status(left: ProfileStatus, right: ProfileStatus) -> ProfileStatus {
    match (left, right) {
        (ProfileStatus::InUse, _) | (_, ProfileStatus::InUse) => ProfileStatus::InUse,
        (ProfileStatus::Unknown, _) | (_, ProfileStatus::Unknown) => ProfileStatus::Unknown,
        _ => ProfileStatus::Available,
    }
}

/// Fail-closed presence check for a lock or owner file: presence counts as `InUse`,
/// `NotFound` counts as `Available`, and any other I/O error counts as `Unknown`.
fn probe_lock_presence(path: &Path) -> ProfileStatus {
    match fs::symlink_metadata(path) {
        Ok(_) => ProfileStatus::InUse,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => ProfileStatus::Available,
        Err(_) => ProfileStatus::Unknown,
    }
}

/// Fail-closed activity probe covering Electron/Chromium singletons (`lockfile`, `SingletonLock`),
/// Electron/Tauri running markers & locks, cross-host `election/` files, and nested WebView2
/// `EBWebView/lockfile` locks (mirroring `dev-docs/DESKTOP_DATA_PROFILES.md`).
fn dir_in_use(dir: &Path) -> ProfileStatus {
    match fs::symlink_metadata(dir) {
        Ok(meta) if !meta.is_dir() || linked(&meta) => return ProfileStatus::Unknown,
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return ProfileStatus::Available,
        Err(_) => return ProfileStatus::Unknown,
    }
    let mut status = ProfileStatus::Available;
    for lock in LOCK_FILES {
        status = combine_status(status, probe_lock_presence(&dir.join(lock)));
        if status == ProfileStatus::InUse {
            return status;
        }
    }
    // Nested WebView2 lockfiles (`developer-mode/local/EBWebView/lockfile`, `local/EBWebView/lockfile`, `EBWebView/lockfile`).
    for nested in [
        dir.join("developer-mode").join("local"),
        dir.join("local"),
        dir.join("browser/shared-v1"),
        dir.join("sidecars/shared-v1"),
        dir.to_path_buf(),
    ] {
        status = combine_status(
            status,
            probe_lock_presence(&nested.join("EBWebView").join("lockfile")),
        );
        if status == ProfileStatus::InUse {
            return status;
        }
    }
    // Cross-host election locks (`client-state/election/` and `election/`).
    for election in [
        dir.join("client-state").join("election"),
        dir.join("election"),
    ] {
        status = combine_status(
            status,
            probe_lock_presence(&election.join("primary.owner.json").join("owner.json")),
        );
        if status == ProfileStatus::InUse {
            return status;
        }
        match fs::read_dir(&election) {
            Ok(entries) => {
                for entry in entries {
                    let Ok(entry) = entry else {
                        status = combine_status(status, ProfileStatus::Unknown);
                        continue;
                    };
                    let name = entry.file_name();
                    let name_str = name.to_string_lossy();
                    #[cfg(not(mobile))]
                    if presence::rune_witness(&name_str) {
                        continue;
                    }
                    if name_str.starts_with("participant.") && name_str.ends_with(".json") {
                        return ProfileStatus::InUse;
                    }
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => status = combine_status(status, ProfileStatus::Unknown),
        }
    }
    // Electron/Tauri running markers in the profile directory.
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return status,
        Err(_) => return ProfileStatus::Unknown,
    };
    for entry in entries {
        let Ok(entry) = entry else {
            status = combine_status(status, ProfileStatus::Unknown);
            continue;
        };
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if MARKER_PREFIXES
            .iter()
            .any(|prefix| name_str.starts_with(prefix))
        {
            return ProfileStatus::InUse;
        }
    }
    status
}

/// Parse a canonical `scopes/<key>-<16 hex>` directory name per `DESKTOP_DATA_PROFILES.md`.
/// Returns `(key, suffix_hex)`. Unrecognized directories (e.g. `scopes/backup`) return `None`.
fn parse_scope_dir_parts(name: &str) -> Option<(&str, &str)> {
    if name.len() <= 17 {
        return None;
    }
    let split = name.len() - 17;
    let bytes = name.as_bytes();
    if bytes[split] != b'-' || !bytes[split + 1..].iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let key = &name[..split];
    if !key
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return None;
    }
    Some((key, &name[split + 1..]))
}

fn parse_scope_dir_name(name: &str) -> Option<&str> {
    parse_scope_dir_parts(name).map(|(key, _)| key)
}

fn tauri_scope_lock_dir(roots: &Roots, dir_name: &str) -> Option<PathBuf> {
    let (_, suffix) = parse_scope_dir_parts(dir_name)?;
    Some(
        roots
            .tauri_data_parent
            .join(format!("{TAURI_SCOPE_PREFIX}{suffix}")),
    )
}

fn rune_scope_status(roots: &Roots, name: &str) -> ProfileStatus {
    #[cfg(not(mobile))]
    if let Err(status) = presence::idle_windows(&roots.rune_state_root().join(name), false) {
        return status;
    }
    rune_lock_status(roots, name)
}

fn rune_lock_status(roots: &Roots, name: &str) -> ProfileStatus {
    #[cfg(not(mobile))]
    {
        let base = roots.rune_state_root();
        combine_status(
            lock_status(crate::host::presence_in_use(&presence::lock_path(
                &base, name,
            ))),
            lock_status(crate::host::desktop_scope_in_use(
                &base.join(format!("{name}.host.lock")),
            )),
        )
    }
    #[cfg(mobile)]
    {
        let _ = (roots, name);
        ProfileStatus::Available
    }
}

fn matches_scope(scope: Option<&str>, name: &str) -> bool {
    scope.is_some_and(|scope| matches_entry_name(scope, name))
}

fn rune_scope_recorded(root: &Path, name: &str) -> bool {
    // Standalone connections use remote-<hash> without either local profile lock.
    ["host.lock", "profile.lock"]
        .iter()
        .any(|suffix| root.join(format!("{name}.{suffix}")).is_file())
}

fn lock_status(status: Option<bool>) -> ProfileStatus {
    match status {
        Some(false) => ProfileStatus::Available,
        Some(true) => ProfileStatus::InUse,
        None => ProfileStatus::Unknown,
    }
}

fn scope_key_from_dir_name(name: &str) -> String {
    parse_scope_dir_name(name).unwrap_or(name).to_owned()
}

fn list_in_roots(
    roots: &Roots,
    selection: &Selection,
    current_key: &str,
    current_scope: Option<&str>,
    pinned: bool,
    next_launch: Option<String>,
) -> ProfileListing {
    let current_name = display_key(current_key).to_owned();
    let mut scope_dirs: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    let rune_root = roots.rune_state_root();
    for parent in [
        roots.electron_base.join("scopes"),
        roots.webview_root.join("scopes"),
        rune_root.clone(),
    ] {
        let Ok(meta) = fs::symlink_metadata(&parent) else {
            continue;
        };
        if !meta.is_dir() || linked(&meta) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&parent) else {
            continue;
        };
        for entry in entries.flatten().take(MAX_SCOPE_ENTRIES) {
            let path = entry.path();
            let Ok(m) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !m.is_dir() || linked(&m) {
                continue;
            }
            let dir_name = entry.file_name().to_string_lossy().into_owned();
            if parse_scope_dir_name(&dir_name).is_none()
                || (parent == rune_root && !rune_scope_recorded(&rune_root, &dir_name))
            {
                continue;
            }
            scope_dirs.entry(dir_name).or_default().push(path);
        }
    }

    let mut current_size = 0u64;
    let mut current_complete = true;
    let mut current_created: Option<u64> = None;
    let mut current_last_used: Option<u64> = None;
    let mut others: Vec<OtherProfileInfo> = Vec::new();

    for (dir_name, paths) in scope_dirs {
        let key = scope_key_from_dir_name(&dir_name);
        let mut size_bytes = 0u64;
        let mut size_complete = true;
        let mut created_at: Option<u64> = None;
        let mut last_used: Option<u64> = None;
        let mut status = rune_scope_status(roots, &dir_name);
        for path in &paths {
            let (sz, comp, cr, lu) = measure_dir(path);
            size_bytes = size_bytes.saturating_add(sz);
            size_complete &= comp;
            if let Some(c) = cr {
                created_at = Some(created_at.map_or(c, |prev| prev.min(c)));
            }
            if let Some(l) = lu {
                last_used = Some(last_used.map_or(l, |prev| prev.max(l)));
            }
            match dir_in_use(path) {
                ProfileStatus::InUse => status = ProfileStatus::InUse,
                ProfileStatus::Unknown if status == ProfileStatus::Available => {
                    status = ProfileStatus::Unknown;
                }
                _ => {}
            }
        }
        // Also probe the Tauri per-scope data directory (`ai.neuralnomads.codenomad.client.scope.s<hash>`)
        // so an open macOS/Linux Tauri WebKit profile is never reported Available (B1).
        if let Some(tauri_dir) = tauri_scope_lock_dir(roots, &dir_name) {
            status = combine_status(status, dir_in_use(&tauri_dir));
        }
        if matches_scope(current_scope, &dir_name) {
            current_size = current_size.saturating_add(size_bytes);
            current_complete &= size_complete;
            if let Some(c) = created_at {
                current_created = Some(current_created.map_or(c, |prev| prev.min(c)));
            }
            if let Some(l) = last_used {
                current_last_used = Some(current_last_used.map_or(l, |prev| prev.max(l)));
            }
        } else {
            let is_default = key == DEFAULT_PROFILE_KEY;
            others.push(OtherProfileInfo {
                id: format!("scope:{dir_name}"),
                name: display_key(&key).to_owned(),
                selectable: matches_scope(selection.scope_dir(&key).as_deref(), &dir_name),
                scope_dir_name: Some(dir_name),
                is_default,
                status,
                size_bytes,
                size_complete,
                created_at_ms: created_at,
                last_used_at_ms: last_used,
            });
        }
    }

    let (sz, comp, cr, lu) = measure_default_profile(roots);
    if current_scope.is_some() {
        let status = combine_status(
            combine_status(
                dir_in_use(&roots.electron_base),
                dir_in_use(&roots.webview_root),
            ),
            dir_in_use(&roots.tauri_data_parent.join(TAURI_STABLE_IDENTIFIER)),
        );
        let status = combine_status(status, rune_scope_status(roots, "default"));
        others.push(OtherProfileInfo {
            id: "default".to_owned(),
            name: DEFAULT_PROFILE_NAME.to_owned(),
            scope_dir_name: None,
            is_default: true,
            selectable: selection.scope_dir(DEFAULT_PROFILE_KEY).is_none(),
            status,
            size_bytes: sz,
            size_complete: comp,
            created_at_ms: cr,
            last_used_at_ms: lu,
        });
    } else {
        current_size = sz;
        current_complete = comp;
        current_created = cr;
        current_last_used = lu;
    }

    others.sort_by_key(|a| std::cmp::Reverse(a.last_used_at_ms));
    ProfileListing {
        current: CurrentProfileInfo {
            name: current_name,
            size_bytes: current_size,
            size_complete: current_complete,
            created_at_ms: current_created,
            last_used_at_ms: current_last_used,
        },
        next_launch,
        pinned,
        profiles: others,
    }
}

pub(crate) fn list() -> ProfileListing {
    if let Ok(profile) = active() {
        let scope = profile.scope_dir();
        let next = (!profile.pinned)
            .then(|| profile.selection.remembered())
            .flatten()
            .map(|key| display_key(&key).to_owned());
        return list_in_roots(
            &profile.roots,
            &profile.selection,
            &profile.key,
            scope.as_deref(),
            profile.pinned,
            next,
        );
    }
    ProfileListing {
        current: CurrentProfileInfo {
            name: DEFAULT_PROFILE_NAME.to_owned(),
            size_bytes: 0,
            size_complete: true,
            created_at_ms: None,
            last_used_at_ms: None,
        },
        next_launch: None,
        pinned: true,
        profiles: Vec::new(),
    }
}

pub(crate) fn choose_next_launch(raw_name: &str) -> ChooseOutcome {
    let Ok(profile) = active() else {
        return ChooseOutcome::Failed;
    };
    if profile.pinned {
        return ChooseOutcome::Pinned;
    }
    let Ok(key) = parse_profile_name(raw_name) else {
        return ChooseOutcome::Invalid;
    };
    match profile.selection.choose(&key) {
        Ok(()) => ChooseOutcome::Updated,
        Err(_) => ChooseOutcome::Failed,
    }
}

fn non_linked_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !linked(&m))
}

fn delete_in_roots(roots: &Roots, current_scope: Option<&str>, id: &str) -> DeleteOutcome {
    let Some(dir_name) = id.strip_prefix("scope:") else {
        return DeleteOutcome::Failed;
    };
    if parse_scope_dir_name(dir_name).is_none()
        || matches_scope(current_scope, dir_name)
        || !roots.electron_base.is_absolute()
        || !roots.webview_root.is_absolute()
    {
        return DeleteOutcome::Failed;
    }
    let mut existing = Vec::new();
    let rune_root = roots.rune_state_root();
    let local_parent = rune_root.parent().map(Path::to_path_buf);
    let scopes = [
        (
            roots.electron_base.clone(),
            roots.electron_base.join("scopes"),
        ),
        (
            roots.webview_root.clone(),
            roots.webview_root.join("scopes"),
        ),
        (local_parent.unwrap_or_default(), rune_root.clone()),
    ];
    for (base, scopes) in scopes {
        if scopes == rune_root && !rune_scope_recorded(&rune_root, dir_name) {
            continue;
        }
        let candidate = scopes.join(dir_name);
        if fs::symlink_metadata(&candidate).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            continue;
        }
        if !non_linked_dir(&base) || !non_linked_dir(&scopes) || !non_linked_dir(&candidate) {
            return DeleteOutcome::Failed;
        }
        existing.push((base, scopes, candidate));
    }
    if existing.is_empty() {
        return DeleteOutcome::Missing;
    }
    #[cfg(not(mobile))]
    let Ok(_windows) = presence::idle_windows(&rune_root.join(dir_name), true) else {
        return DeleteOutcome::InUse;
    };
    let tauri_lock = tauri_scope_lock_dir(roots, dir_name);
    for (base, scopes, path) in &existing {
        // Re-verify non-symlink ancestors and idle immediately before each deletion.
        if !non_linked_dir(base) || !non_linked_dir(scopes) || !non_linked_dir(path) {
            return DeleteOutcome::Failed;
        }
        if rune_lock_status(roots, dir_name) != ProfileStatus::Available
            || existing
                .iter()
                .any(|(_, _, dir)| dir_in_use(dir) != ProfileStatus::Available)
            || tauri_lock
                .as_ref()
                .is_some_and(|dir| dir_in_use(dir) != ProfileStatus::Available)
        {
            return DeleteOutcome::InUse;
        }
        if fs::remove_dir_all(path).is_err() {
            return DeleteOutcome::Failed;
        }
    }
    DeleteOutcome::Deleted
}

pub(crate) fn delete_profile(id: &str) -> DeleteOutcome {
    let Ok(profile) = active() else {
        return DeleteOutcome::Failed;
    };
    let scope = profile.scope_dir();
    let result = delete_in_roots(&profile.roots, scope.as_deref(), id);
    if result == DeleteOutcome::Deleted
        && let Some(scope) = id.strip_prefix("scope:")
        && let Some(key) = parse_scope_dir_name(scope)
    {
        profile.selection.forget_scope(key, scope);
    }
    result
}

struct Relaunch {
    executable: PathBuf,
    appimage: bool,
    expected: String,
}

static RELAUNCH: Mutex<Option<Relaunch>> = Mutex::new(None);

#[cfg(not(mobile))]
pub(super) fn cancel_relaunch() {
    if let Ok(mut pending) = RELAUNCH.lock() {
        pending.take();
    }
}

#[cfg(target_os = "linux")]
fn has_only_plain_components(path: &Path) -> bool {
    use std::path::Component;
    if !path.is_absolute() {
        return false;
    }
    let mut cursor = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => return false,
            Component::CurDir => continue,
            Component::RootDir | Component::Prefix(_) => cursor.push(component.as_os_str()),
            Component::Normal(part) => {
                cursor.push(part);
                let Ok(meta) = fs::symlink_metadata(&cursor) else {
                    return false;
                };
                if linked(&meta) {
                    return false;
                }
            }
        }
    }
    true
}

#[cfg(target_os = "linux")]
fn validated_appimage_executable(
    current_exe: &Path,
    appimage: Option<&std::ffi::OsStr>,
    appdir: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    use std::{os::unix::fs::PermissionsExt, path::Component};

    let appdir = PathBuf::from(appdir.filter(|value| !value.is_empty())?);
    if !appdir.is_absolute()
        || appdir
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return None;
    }
    let canonical_appdir = fs::canonicalize(&appdir).ok()?;
    if !fs::metadata(&canonical_appdir).is_ok_and(|meta| meta.is_dir()) {
        return None;
    }
    let canonical_exe = fs::canonicalize(current_exe).ok()?;
    if !canonical_exe.starts_with(&canonical_appdir) {
        return None;
    }

    let appimage = PathBuf::from(appimage.filter(|value| !value.is_empty())?);
    if !has_only_plain_components(&appimage) {
        return None;
    }
    let meta = fs::symlink_metadata(&appimage).ok()?;
    let executable = meta.permissions().mode() & 0o111 != 0;
    (meta.is_file() && !linked(&meta) && executable).then_some(appimage)
}

#[cfg(not(mobile))]
fn resolve_relaunch_executable(
    current_exe: PathBuf,
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] appimage: Option<
        &std::ffi::OsStr,
    >,
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] appdir: Option<&std::ffi::OsStr>,
) -> (PathBuf, bool) {
    #[cfg(target_os = "linux")]
    if let Some(path) = validated_appimage_executable(&current_exe, appimage, appdir) {
        return (path, true);
    }
    (current_exe, false)
}

#[cfg(not(mobile))]
pub(crate) fn relaunch(expected: &str) -> bool {
    let Ok(profile) = active() else {
        return false;
    };
    if super::updater::has_pending_install()
        || super::automation::has_pending_relaunch()
        || profile.pinned
        || profile
            .selection
            .remembered()
            .is_none_or(|key| key == profile.key || display_key(&key) != expected)
    {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let (executable, appimage) = resolve_relaunch_executable(
        exe,
        std::env::var_os("APPIMAGE").as_deref(),
        std::env::var_os("APPDIR").as_deref(),
    );
    let Ok(mut pending) = RELAUNCH.lock() else {
        return false;
    };
    *pending = Some(Relaunch {
        executable,
        appimage,
        expected: expected.to_owned(),
    });
    true
}

fn relaunch_command(
    executable: &Path,
    config_file: &Path,
    appimage: bool,
) -> std::process::Command {
    use std::process::{Command, Stdio};
    let mut command = Command::new(executable);
    command
        .env("CLI_CONFIG", config_file)
        .env_remove("RUNE_RESTORE_PROFILE")
        .env_remove("RUNE_AUTOMATION_PROFILE")
        .env_remove("CODENOMAD_AUTOMATION_RELAUNCH")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if appimage {
        command
            .env_remove("APPIMAGE")
            .env_remove("APPDIR")
            .env_remove("ARGV0")
            .env_remove("OWD");
    }
    command
}

pub(crate) fn finish_relaunch() {
    // The old backend can stay alive for attached Rune windows in its own scope.
    // Start the newly selected scope after saving this window and before waiting for that backend.
    if let Some(plan) = RELAUNCH.lock().ok().and_then(|mut pending| pending.take())
        && let Ok(profile) = active()
        && profile
            .selection
            .remembered()
            .is_some_and(|key| key != profile.key && display_key(&key) == plan.expected)
    {
        let mut command = relaunch_command(&plan.executable, &profile.config_file, plan.appimage);
        if let Err(error) = codenomad_host_process::spawn_detached(&mut command) {
            eprintln!("Failed to relaunch CodeNomad Rune: {error}");
        }
    }
}

pub(crate) fn format_size(bytes: u64, locale: &str) -> String {
    let units = if locale.starts_with("fr") {
        ["o", "ko", "Mo", "Go", "To"]
    } else {
        ["B", "KB", "MB", "GB", "TB"]
    };
    let mut value = bytes as f64;
    let mut idx = 0usize;
    while value >= 1000.0 && idx + 1 < units.len() {
        value /= 1000.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes} {}", units[0])
    } else {
        let formatted = format!("{value:.1}");
        let formatted = if locale.starts_with("fr") {
            formatted.replace('.', ",")
        } else {
            formatted
        };
        format!("{formatted} {}", units[idx])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_names_and_extracts_scope_keys() {
        assert_eq!(
            normalize_profile_input("default").as_deref(),
            Some("default")
        );
        assert_eq!(
            normalize_profile_input("STABLE").as_deref(),
            Some("default")
        );
        assert_eq!(normalize_profile_input("dev").as_deref(), Some("dev"));
        assert_eq!(normalize_profile_input("  "), None);
        assert_eq!(normalize_profile_input("../evil"), None);
        assert_eq!(scope_key_from_dir_name("dev-0123456789abcdef"), "dev");
        assert_eq!(scope_key_from_dir_name("stable-fedcba9876543210"), "stable");
    }

    #[test]
    fn lists_and_deletes_only_non_current_available_scopes() {
        let root = std::env::temp_dir().join(format!(
            "rune-data-profiles-{}",
            codenomad_client::http::client_id().unwrap()
        ));
        let roots = Roots {
            electron_base: root.join("electron"),
            webview_root: root.join("webview"),
            tauri_data_parent: root.join("tauri-data"),
        };
        let selection = Selection::new(
            None,
            &root,
            &root,
            roots.electron_base.clone(),
            &roots.tauri_data_parent,
        );
        let scope = selection.scope_dir("dev").unwrap();
        let current = Some(scope.as_str());
        let dev_dir = roots.electron_base.join("scopes").join(&scope);
        let qa_dir = roots.electron_base.join("scopes/qa-1122334455667788");
        let rune_root = roots.rune_state_root();
        let qa_state = rune_root.join("qa-1122334455667788");
        let remote_state = rune_root.join("remote-1234567890abcdef");
        fs::create_dir_all(&dev_dir).unwrap();
        fs::create_dir_all(&qa_dir).unwrap();
        fs::create_dir_all(&qa_state).unwrap();
        fs::create_dir_all(&remote_state).unwrap();
        fs::write(rune_root.join("qa-1122334455667788.host.lock"), b"").unwrap();
        fs::write(qa_state.join("workspace-file-drafts.json"), b"{}").unwrap();
        fs::write(dev_dir.join("state.json"), b"{\"ok\":true}").unwrap();
        fs::write(qa_dir.join("state.json"), b"{\"qa\":1}").unwrap();

        let list = || list_in_roots(&roots, &selection, "dev", current, true, None);
        let listed = list();
        assert_eq!(listed.current.name, "dev");
        assert!(listed.current.size_bytes > 0);
        assert_eq!(listed.profiles.len(), 2);
        let qa = listed.profiles.iter().find(|row| row.name == "qa").unwrap();
        assert!(!qa.selectable);
        assert_eq!(qa.status, ProfileStatus::Available);

        assert_eq!(
            delete_in_roots(&roots, current, &format!("scope:{scope}")),
            DeleteOutcome::Failed
        );
        assert_eq!(
            delete_in_roots(&roots, current, "scope:qa-1122334455667788"),
            DeleteOutcome::Deleted
        );
        assert!(!qa_dir.exists());
        assert!(!qa_state.exists());
        assert!(dev_dir.exists());
        assert_eq!(
            delete_in_roots(&roots, current, "scope:remote-1234567890abcdef"),
            DeleteOutcome::Missing
        );
        assert!(remote_state.exists());

        // Active Chromium/WebView2/election/running markers must be reported InUse and refused.
        let live_dir = roots.electron_base.join("scopes/live-0011223344556677");
        fs::create_dir_all(&live_dir).unwrap();
        fs::write(live_dir.join("lockfile"), b"").unwrap();
        assert_eq!(dir_in_use(&live_dir), ProfileStatus::InUse);
        assert_eq!(
            delete_in_roots(&roots, current, "scope:live-0011223344556677"),
            DeleteOutcome::InUse
        );
        assert!(live_dir.exists());

        let webview_live = roots
            .webview_root
            .join("scopes/wv-0011223344556677/browser/shared-v1/EBWebView");
        fs::create_dir_all(&webview_live).unwrap();
        fs::write(webview_live.join("lockfile"), b"").unwrap();
        assert_eq!(
            delete_in_roots(&roots, current, "scope:wv-0011223344556677"),
            DeleteOutcome::InUse
        );

        // Electron `client-state/election` participant marker must block deletion (B1).
        let election_dir = roots
            .electron_base
            .join("scopes/el-1234567890abcdef/client-state/election");
        fs::create_dir_all(&election_dir).unwrap();
        fs::write(election_dir.join("participant.1.json"), b"{}").unwrap();
        assert_eq!(
            delete_in_roots(&roots, current, "scope:el-1234567890abcdef"),
            DeleteOutcome::InUse
        );

        // Tauri per-scope lock directory (`ai.neuralnomads.codenomad.client.scope.s<hash>`)
        // must mark the profile InUse and refuse deletion even when Electron/WebView dirs are clean (B1).
        let tauri_scope_electron = roots.electron_base.join("scopes/mac-aabbccddeeff0011");
        let tauri_lock_dir = roots
            .tauri_data_parent
            .join("ai.neuralnomads.codenomad.client.scope.saabbccddeeff0011");
        fs::create_dir_all(&tauri_scope_electron).unwrap();
        fs::create_dir_all(&tauri_lock_dir).unwrap();
        fs::write(
            tauri_lock_dir.join("client-state.running.99.host.lock"),
            b"",
        )
        .unwrap();
        let listed_tauri = list();
        let mac_entry = listed_tauri
            .profiles
            .iter()
            .find(|p| p.id == "scope:mac-aabbccddeeff0011")
            .expect("mac scope listed");
        assert_eq!(mac_entry.status, ProfileStatus::InUse);
        assert_eq!(
            delete_in_roots(&roots, current, "scope:mac-aabbccddeeff0011"),
            DeleteOutcome::InUse
        );
        assert!(tauri_scope_electron.exists());

        // Unrecognized directories inside scopes/ must be ignored on list and refused on delete (M4).
        let backup_dir = roots.electron_base.join("scopes/backup");
        fs::create_dir_all(&backup_dir).unwrap();
        fs::write(backup_dir.join("keep.txt"), b"keep").unwrap();
        let listed_with_backup = list();
        assert!(
            listed_with_backup
                .profiles
                .iter()
                .all(|p| p.name != "backup")
        );
        assert_eq!(
            delete_in_roots(&roots, current, "scope:backup"),
            DeleteOutcome::Failed
        );
        assert!(backup_dir.exists());

        assert_eq!(
            delete_in_roots(&roots, current, "scope:C:evil"),
            DeleteOutcome::Failed
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn desktop_roots_ignore_empty_and_relative_env_paths() {
        let home = if cfg!(windows) {
            PathBuf::from(r"C:\Users\Alice")
        } else {
            PathBuf::from("/home/alice")
        };
        for bad in ["", "relative/dir"] {
            let (electron_base, local, tauri_parent) =
                desktop_roots_with(&home, |_| Some(PathBuf::from(bad)));
            assert!(
                electron_base.is_absolute(),
                "electron_base must stay absolute for {bad:?}, got {}",
                electron_base.display()
            );
            assert!(
                local.is_absolute(),
                "local must stay absolute for {bad:?}, got {}",
                local.display()
            );
            assert!(
                tauri_parent.is_absolute(),
                "tauri_parent must stay absolute for {bad:?}, got {}",
                tauri_parent.display()
            );
            #[cfg(target_os = "windows")]
            {
                assert_eq!(
                    electron_base,
                    home.join("AppData/Roaming").join("CodeNomad")
                );
                assert_eq!(local, home.join("AppData/Local"));
                assert_eq!(tauri_parent, home.join("AppData/Roaming"));
            }
            #[cfg(not(any(target_os = "windows", target_os = "macos")))]
            {
                assert_eq!(electron_base, home.join(".config").join("CodeNomad"));
                assert_eq!(local, home.join(".local/share"));
                assert_eq!(tauri_parent, home.join(".local/share"));
            }
        }
        #[cfg(target_os = "windows")]
        {
            let custom_roaming = PathBuf::from(r"D:\Profiles\Roaming");
            let custom_local = PathBuf::from(r"D:\Profiles\Local");
            let (electron_base, local, tauri_parent) =
                desktop_roots_with(&home, |name| match name {
                    "APPDATA" => Some(custom_roaming.clone()),
                    "LOCALAPPDATA" => Some(custom_local.clone()),
                    _ => None,
                });
            assert_eq!(electron_base, custom_roaming.join("CodeNomad"));
            assert_eq!(local, custom_local);
            assert_eq!(tauri_parent, custom_roaming);
        }
    }

    #[test]
    fn relaunch_command_clears_handoff_and_appimage_env_while_preserving_config() {
        let exe = Path::new("/opt/codenomad/codenomad-rune");
        let config = Path::new("/home/alice/.config/codenomad/config.yaml");
        let envs_of = |appimage| {
            let command = relaunch_command(exe, config, appimage);
            assert_eq!(command.get_program(), exe.as_os_str());
            command
                .get_envs()
                .map(|(k, v)| {
                    (
                        k.to_string_lossy().into_owned(),
                        v.map(|s| s.to_os_string()),
                    )
                })
                .collect::<BTreeMap<_, _>>()
        };

        let appimage_envs = envs_of(true);
        assert_eq!(
            appimage_envs.get("CLI_CONFIG"),
            Some(&Some(config.as_os_str().to_os_string()))
        );
        for key in [
            "RUNE_RESTORE_PROFILE",
            "RUNE_AUTOMATION_PROFILE",
            "CODENOMAD_AUTOMATION_RELAUNCH",
            "APPIMAGE",
            "APPDIR",
            "ARGV0",
            "OWD",
        ] {
            assert_eq!(
                appimage_envs.get(key),
                Some(&None),
                "{key} must be explicitly removed from AppImage relaunch environment"
            );
        }

        let plain_envs = envs_of(false);
        assert_eq!(
            plain_envs.get("CLI_CONFIG"),
            Some(&Some(config.as_os_str().to_os_string()))
        );
        for key in [
            "RUNE_RESTORE_PROFILE",
            "RUNE_AUTOMATION_PROFILE",
            "CODENOMAD_AUTOMATION_RELAUNCH",
        ] {
            assert_eq!(
                plain_envs.get(key),
                Some(&None),
                "{key} must be explicitly removed from non-AppImage relaunch environment"
            );
        }
        for key in ["APPIMAGE", "APPDIR", "ARGV0", "OWD"] {
            assert_eq!(
                plain_envs.get(key),
                None,
                "{key} must not be removed for non-AppImage relaunch"
            );
        }
    }

    #[cfg(all(not(mobile), not(target_os = "linux")))]
    #[test]
    fn non_linux_relaunch_ignores_appimage_env() {
        let exe = PathBuf::from(r"C:\Apps\CodeNomad\codenomad-rune.exe");
        let (resolved, appimage) = resolve_relaunch_executable(
            exe.clone(),
            Some(std::ffi::OsStr::new("/opt/CodeNomad.AppImage")),
            Some(std::ffi::OsStr::new("/tmp/.mount_CodeNo")),
        );
        assert_eq!(resolved, exe);
        assert!(!appimage);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_appimage_relaunch_validates_appdir_containment_paths_and_execute_bits() {
        use std::{
            ffi::OsStr,
            os::unix::fs::{PermissionsExt, symlink},
        };

        let base = fs::canonicalize(std::env::temp_dir()).unwrap();
        let root = base.join(format!(
            "rune-appimage-relaunch-{}",
            codenomad_client::http::client_id().unwrap()
        ));
        let appdir = root.join("mount");
        let bin_dir = appdir.join("usr/bin");
        let outside_dir = root.join("outside");
        let bundle_dir = root.join("bundle");
        let nested_dir = bundle_dir.join("sub");
        fs::create_dir_all(&bin_dir).unwrap();
        fs::create_dir_all(&outside_dir).unwrap();
        fs::create_dir_all(&nested_dir).unwrap();

        let inside_exe = bin_dir.join("codenomad-rune");
        let outside_exe = outside_dir.join("codenomad-rune");
        let valid_appimage = bundle_dir.join("CodeNomad.AppImage");
        let non_exec_appimage = bundle_dir.join("CodeNomad-noexec.AppImage");
        for path in [
            &inside_exe,
            &outside_exe,
            &valid_appimage,
            &non_exec_appimage,
        ] {
            fs::write(path, b"#!/bin/sh\n").unwrap();
        }
        fs::set_permissions(&valid_appimage, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&non_exec_appimage, fs::Permissions::from_mode(0o644)).unwrap();

        let symlink_file = bundle_dir.join("link.AppImage");
        symlink(&valid_appimage, &symlink_file).unwrap();
        let symlink_parent = root.join("link-bundle");
        symlink(&bundle_dir, &symlink_parent).unwrap();
        let through_symlink_parent = symlink_parent.join("CodeNomad.AppImage");
        let with_parent_dir = nested_dir.join("../CodeNomad.AppImage");
        let dir_as_appimage = bundle_dir.join("dir.AppImage");
        fs::create_dir_all(&dir_as_appimage).unwrap();

        // Valid AppImage: APPDIR set, current_exe inside APPDIR, plain executable regular file.
        assert_eq!(
            resolve_relaunch_executable(
                inside_exe.clone(),
                Some(valid_appimage.as_os_str()),
                Some(appdir.as_os_str()),
            ),
            (valid_appimage.clone(), true)
        );

        // Missing or empty APPDIR -> rejected.
        for bad_appdir in [
            None,
            Some(OsStr::new("")),
            Some(OsStr::new("relative/mount")),
        ] {
            assert_eq!(
                resolve_relaunch_executable(
                    inside_exe.clone(),
                    Some(valid_appimage.as_os_str()),
                    bad_appdir,
                ),
                (inside_exe.clone(), false)
            );
        }
        let appdir_with_dotdot = root.join("bundle/../mount");
        assert_eq!(
            resolve_relaunch_executable(
                inside_exe.clone(),
                Some(valid_appimage.as_os_str()),
                Some(appdir_with_dotdot.as_os_str()),
            ),
            (inside_exe.clone(), false)
        );

        // Non-AppImage binary outside APPDIR (e.g. started from an AppImage terminal) -> rejected.
        assert_eq!(
            resolve_relaunch_executable(
                outside_exe.clone(),
                Some(valid_appimage.as_os_str()),
                Some(appdir.as_os_str()),
            ),
            (outside_exe.clone(), false)
        );

        // Relative, '..', symlink file, symlink parent, directory, non-executable -> all rejected.
        let relative_appimage = PathBuf::from("CodeNomad.AppImage");
        for bad_appimage in [
            &relative_appimage,
            &with_parent_dir,
            &symlink_file,
            &through_symlink_parent,
            &dir_as_appimage,
            &non_exec_appimage,
        ] {
            assert_eq!(
                resolve_relaunch_executable(
                    inside_exe.clone(),
                    Some(bad_appimage.as_os_str()),
                    Some(appdir.as_os_str()),
                ),
                (inside_exe.clone(), false),
                "expected rejection for {}",
                bad_appimage.display()
            );
        }

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn default_profile_metrics_include_rune_state_whether_active_or_listed_as_other() {
        let root = std::env::temp_dir().join(format!(
            "rune-default-profile-metrics-{}",
            codenomad_client::http::client_id().unwrap()
        ));
        let roots = Roots {
            electron_base: root.join("electron"),
            webview_root: root.join("local/ai.neuralnomads.codenomad.client-v2"),
            tauri_data_parent: root.join("tauri-data"),
        };
        let selection = Selection::new(
            None,
            &root,
            &root,
            roots.electron_base.clone(),
            &roots.tauri_data_parent,
        );
        // When webview_root contains only scopes/ and no default Rune state exists,
        // scopes/ must not seed default profile size or timestamps.
        let scoped_webview = roots
            .webview_root
            .join("scopes/dev-0123456789abcdef/browser/shared-v1");
        fs::create_dir_all(&scoped_webview).unwrap();
        fs::write(scoped_webview.join("cache.bin"), vec![b'x'; 4096]).unwrap();
        assert_eq!(measure_default_profile(&roots), (0, true, None, None));

        // On case-insensitive platforms, uppercase SCOPES/ is also skipped cleanly.
        #[cfg(any(windows, target_os = "macos"))]
        {
            fs::remove_dir_all(roots.webview_root.join("scopes")).unwrap();
            let upper_scoped = roots
                .webview_root
                .join("SCOPES/dev-0123456789abcdef/browser/shared-v1");
            fs::create_dir_all(&upper_scoped).unwrap();
            fs::write(upper_scoped.join("cache.bin"), vec![b'y'; 2048]).unwrap();
            assert_eq!(measure_default_profile(&roots), (0, true, None, None));
        }

        let default_rune = roots.rune_state_root().join("default");
        let default_webview = roots.webview_root.join("browser/shared-v1");
        fs::create_dir_all(&default_rune).unwrap();
        fs::create_dir_all(&default_webview).unwrap();
        let rune_payload = b"{\"tabs\":[\"default-state\"]}";
        let webview_payload = b"default-webview-data";
        fs::write(default_rune.join("state.json"), rune_payload).unwrap();
        fs::write(default_webview.join("cache.bin"), webview_payload).unwrap();

        let expected_size = (rune_payload.len() + webview_payload.len()) as u64;

        let active_default =
            list_in_roots(&roots, &selection, DEFAULT_PROFILE_KEY, None, false, None);
        assert_eq!(active_default.current.name, DEFAULT_PROFILE_NAME);
        assert_eq!(active_default.current.size_bytes, expected_size);
        assert!(active_default.current.size_complete);
        assert!(active_default.current.last_used_at_ms.is_some());

        let dev_scope = selection.scope_dir("dev").unwrap();
        let other_default = list_in_roots(
            &roots,
            &selection,
            "dev",
            Some(dev_scope.as_str()),
            false,
            None,
        );
        let default_row = other_default
            .profiles
            .iter()
            .find(|row| row.id == "default")
            .expect("default profile listed in others");
        assert_eq!(default_row.size_bytes, expected_size);
        assert!(default_row.size_complete);
        assert!(default_row.last_used_at_ms.is_some());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn default_profile_metrics_reject_linked_rune_state_ancestors_and_leaf() {
        fn create_dir_link(link: &Path, target: &Path) {
            #[cfg(windows)]
            {
                use std::{
                    os::windows::process::CommandExt,
                    process::{Command, Stdio},
                };
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                let output = Command::new("cmd.exe")
                    .args(["/d", "/c", "mklink", "/J"])
                    .arg(link)
                    .arg(target)
                    .creation_flags(CREATE_NO_WINDOW)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .output()
                    .expect("run mklink /J");
                assert!(
                    output.status.success(),
                    "mklink /J failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(target, link).expect("create dir symlink");
            }
        }

        fn remove_dir_link(link: &Path) {
            #[cfg(windows)]
            let _ = fs::remove_dir(link);
            #[cfg(unix)]
            let _ = fs::remove_file(link);
        }

        let root = std::env::temp_dir().join(format!(
            "rune-default-profile-links-{}",
            codenomad_client::http::client_id().unwrap()
        ));
        let outside = root.join("outside");
        let outside_rune = outside.join("rune");
        let outside_default = outside_rune.join("default");
        fs::create_dir_all(&outside_default).unwrap();
        fs::write(outside_default.join("secret.bin"), vec![b's'; 512]).unwrap();

        let make_roots = |case: &str| {
            let local = root.join(case).join("local");
            fs::create_dir_all(&local).unwrap();
            Roots {
                electron_base: root.join(case).join("electron"),
                webview_root: local.join("ai.neuralnomads.codenomad.client-v2"),
                tauri_data_parent: root.join(case).join("tauri-data"),
            }
        };

        // 1. Intermediate `CodeNomad` is a symlink/junction pointing outside the profile.
        let roots_codenomad = make_roots("linked-codenomad");
        let codenomad_link = roots_codenomad.webview_root.with_file_name("CodeNomad");
        create_dir_link(&codenomad_link, &outside);
        assert_eq!(
            measure_default_profile(&roots_codenomad),
            (0, false, None, None)
        );
        remove_dir_link(&codenomad_link);

        // 2. Intermediate `CodeNomad/rune` is a symlink/junction pointing outside the profile.
        let roots_rune = make_roots("linked-rune");
        let rune_link = roots_rune.rune_state_root();
        fs::create_dir_all(rune_link.parent().unwrap()).unwrap();
        create_dir_link(&rune_link, &outside_rune);
        let wv_dir = roots_rune.webview_root.join("browser").join("shared-v1");
        fs::create_dir_all(&wv_dir).unwrap();
        let wv_file = wv_dir.join("cache.bin");
        fs::write(&wv_file, b"local-wv").unwrap();
        let (sz, complete, created, last_used) = measure_default_profile(&roots_rune);
        assert_eq!(sz, 8);
        assert!(!complete);
        if fs::symlink_metadata(&wv_file)
            .and_then(|meta| meta.created())
            .is_ok()
        {
            assert!(created.is_some());
        }
        assert!(last_used.is_some());
        remove_dir_link(&rune_link);

        // 3. Leaf `CodeNomad/rune/default` is a symlink/junction pointing outside the profile.
        let roots_leaf = make_roots("linked-leaf");
        let rune_root = roots_leaf.rune_state_root();
        fs::create_dir_all(&rune_root).unwrap();
        let leaf_link = rune_root.join("default");
        create_dir_link(&leaf_link, &outside_default);
        assert_eq!(measure_default_profile(&roots_leaf), (0, false, None, None));
        remove_dir_link(&leaf_link);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn formats_profile_sizes_for_en_and_fr() {
        assert_eq!(format_size(512, "en"), "512 B");
        assert_eq!(format_size(512, "fr"), "512 o");
        assert_eq!(format_size(1_500_000, "en"), "1.5 MB");
        assert_eq!(format_size(1_500_000, "fr"), "1,5 Mo");
    }
}
