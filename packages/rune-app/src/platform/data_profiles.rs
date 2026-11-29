//! Desktop data-profile discovery, next-launch selection and safe cleanup
//! mirroring `dev-docs/DESKTOP_DATA_PROFILES.md` without changing Rune's default profile.
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_SCOPE_ENTRIES: usize = 512;
const MAX_SIZE_ENTRIES: usize = 20_000;
const MAX_SIZE_DEPTH: usize = 32;
const DEFAULT_PROFILE_KEY: &str = "stable";
const DEFAULT_PROFILE_NAME: &str = "default";

const LOCK_FILES: [&str; 4] = [
    "client-state.primary.lock",
    "client-state.registration.lock",
    "lockfile",
    "SingletonLock",
];
const MARKER_PREFIXES: [&str; 2] = [".codenomad.running.", "client-state.running."];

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
    let key = crate::host::profile_name(raw).ok()?;
    Some(display_key(&key).to_owned())
}

fn legacy_channel_key(value: &str) -> String {
    let mut normalized = String::new();
    for ch in value.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            normalized.push(ch);
        } else if !normalized.ends_with('-') {
            normalized.push('-');
        }
    }
    normalized
}

fn current_profile_key() -> (String, bool) {
    if let Some(raw) = super::setting("CODENOMAD_PROFILE")
        && !raw.trim().is_empty()
        && let Ok(key) = crate::host::profile_name(&raw)
    {
        return (key, true);
    }
    if let Some(raw) = super::setting("CODENOMAD_UPDATE_CHANNEL")
        && !raw.trim().is_empty()
    {
        let key = legacy_channel_key(&raw);
        if !key.is_empty() {
            return (key, true);
        }
    }
    if cfg!(debug_assertions) {
        ("dev".to_owned(), true)
    } else {
        // Shortcut: Rune does not yet consume `choices.json` at bootstrap; keep next-launch
        // switching pinned until startup profile selection and clean exit relaunch are wired.
        (DEFAULT_PROFILE_KEY.to_owned(), true)
    }
}

const TAURI_IDENTIFIER: &str = "ai.neuralnomads.codenomad.client";
const TAURI_SCOPE_PREFIX: &str = "ai.neuralnomads.codenomad.client.scope.s";

#[derive(Clone, Debug)]
struct Roots {
    electron_base: PathBuf,
    webview_root: PathBuf,
    tauri_data_parent: PathBuf,
}

fn desktop_roots() -> Option<Roots> {
    #[cfg(target_os = "windows")]
    {
        let appdata = super::setting("APPDATA").map(PathBuf::from)?;
        let local = super::setting("LOCALAPPDATA").map(PathBuf::from)?;
        if !appdata.is_absolute() || !local.is_absolute() {
            return None;
        }
        Some(Roots {
            electron_base: appdata.join("CodeNomad"),
            webview_root: local.join("ai.neuralnomads.codenomad.client-v2"),
            tauri_data_parent: appdata,
        })
    }
    #[cfg(target_os = "macos")]
    {
        let home = super::setting("HOME").map(PathBuf::from)?;
        if !home.is_absolute() {
            return None;
        }
        let app_support = home.join("Library").join("Application Support");
        Some(Roots {
            electron_base: app_support.join("CodeNomad"),
            webview_root: app_support.join("ai.neuralnomads.codenomad.client-v2"),
            tauri_data_parent: app_support,
        })
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let home = super::setting("HOME").map(PathBuf::from)?;
        if !home.is_absolute() {
            return None;
        }
        let config_dir = super::setting("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        let data_dir = super::setting("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".local").join("share"));
        Some(Roots {
            electron_base: config_dir.join("CodeNomad"),
            webview_root: data_dir.join("ai.neuralnomads.codenomad.client-v2"),
            tauri_data_parent: data_dir,
        })
    }
}

fn linked(meta: &fs::Metadata) -> bool {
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

fn measure_dir(root: &Path) -> (u64, bool, Option<u64>, Option<u64>) {
    measure_dir_excluding(root, None)
}

fn measure_dir_excluding(
    root: &Path,
    skip_top_child: Option<&str>,
) -> (u64, bool, Option<u64>, Option<u64>) {
    let Ok(meta) = fs::symlink_metadata(root) else {
        return (0, true, None, None);
    };
    if linked(&meta) || !meta.is_dir() {
        return (0, false, None, None);
    }
    let created = meta.created().ok().and_then(system_time_ms);
    let mut last_used = meta.modified().ok().and_then(system_time_ms);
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
                && skip_top_child.is_some_and(|skip| entry.file_name().to_string_lossy() == skip)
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
    if name.len() <= 17
        || name.starts_with('.')
        || name.contains(['/', '\\', ':', '\0'])
        || name.chars().any(char::is_control)
    {
        return None;
    }
    let split = name.len() - 17;
    let bytes = name.as_bytes();
    if bytes[split] != b'-' || !bytes[split + 1..].iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let key = &name[..split];
    if key.is_empty() || key == "." || key == ".." {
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

fn scope_key_from_dir_name(name: &str) -> String {
    parse_scope_dir_name(name).unwrap_or(name).to_owned()
}

fn next_launch_path(roots: &Roots) -> PathBuf {
    roots
        .electron_base
        .join("profile-selection")
        .join("rune-next-launch.json")
}

fn read_next_launch(roots: &Roots) -> Option<String> {
    let path = next_launch_path(roots);
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || linked(&meta) || meta.len() > 512 {
        return None;
    }
    let bytes = fs::read(&path).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let raw = value["profile"].as_str()?;
    normalize_profile_input(raw)
}

fn write_next_launch(roots: &Roots, profile_name: &str) -> std::io::Result<()> {
    let path = next_launch_path(roots);
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("missing selection directory"))?;
    fs::create_dir_all(parent)?;
    let parent_meta = fs::symlink_metadata(parent)?;
    if !parent_meta.is_dir() || linked(&parent_meta) {
        return Err(std::io::Error::other("invalid selection directory"));
    }
    let bytes = json!({ "version": 1, "profile": profile_name })
        .to_string()
        .into_bytes();
    let tmp = parent.join(format!(
        ".next-launch-{}.tmp",
        codenomad_client::http::client_id().map_err(std::io::Error::other)?
    ));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let write_res = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

fn list_in_roots(roots: &Roots, current_key: &str, pinned: bool) -> ProfileListing {
    let current_name = display_key(current_key).to_owned();
    let mut scope_dirs: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for parent in [
        roots.electron_base.join("scopes"),
        roots.webview_root.join("scopes"),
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
            if parse_scope_dir_name(&dir_name).is_none() {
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
        let mut status = ProfileStatus::Available;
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
        if key == current_key {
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

    if current_key != DEFAULT_PROFILE_KEY
        && !others.iter().any(|p| p.is_default)
        && roots.electron_base.join("client-state.json").is_file()
    {
        let (sz, comp, cr, lu) = measure_dir_excluding(&roots.webview_root, Some("scopes"));
        let status = combine_status(
            combine_status(
                dir_in_use(&roots.electron_base),
                dir_in_use(&roots.webview_root),
            ),
            dir_in_use(&roots.tauri_data_parent.join(TAURI_IDENTIFIER)),
        );
        others.push(OtherProfileInfo {
            id: "default".to_owned(),
            name: DEFAULT_PROFILE_NAME.to_owned(),
            scope_dir_name: None,
            is_default: true,
            status,
            size_bytes: sz,
            size_complete: comp,
            created_at_ms: cr,
            last_used_at_ms: lu,
        });
    }

    others.sort_by_key(|a| std::cmp::Reverse(a.last_used_at_ms));
    let next_launch = if pinned {
        None
    } else {
        read_next_launch(roots)
    };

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
    let (current_key, pinned) = current_profile_key();
    if let Some(roots) = desktop_roots() {
        return list_in_roots(&roots, &current_key, pinned);
    }
    ProfileListing {
        current: CurrentProfileInfo {
            name: display_key(&current_key).to_owned(),
            size_bytes: 0,
            size_complete: true,
            created_at_ms: None,
            last_used_at_ms: None,
        },
        next_launch: None,
        pinned,
        profiles: Vec::new(),
    }
}

pub(crate) fn choose_next_launch(raw_name: &str) -> ChooseOutcome {
    let (_, pinned) = current_profile_key();
    if pinned {
        return ChooseOutcome::Pinned;
    }
    let Some(name) = normalize_profile_input(raw_name) else {
        return ChooseOutcome::Invalid;
    };
    let Some(roots) = desktop_roots() else {
        return ChooseOutcome::Failed;
    };
    match write_next_launch(&roots, &name) {
        Ok(()) => ChooseOutcome::Updated,
        Err(_) => ChooseOutcome::Failed,
    }
}

fn non_linked_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !linked(&m))
}

fn delete_in_roots(roots: &Roots, current_key: &str, id: &str) -> DeleteOutcome {
    let Some(dir_name) = id.strip_prefix("scope:") else {
        return DeleteOutcome::Failed;
    };
    let Some(key) = parse_scope_dir_name(dir_name) else {
        return DeleteOutcome::Failed;
    };
    if key == current_key || key == DEFAULT_PROFILE_KEY {
        return DeleteOutcome::Failed;
    }
    let mut existing = Vec::new();
    for base in [&roots.electron_base, &roots.webview_root] {
        let scopes = base.join("scopes");
        let candidate = scopes.join(dir_name);
        if fs::symlink_metadata(&candidate).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            continue;
        }
        if !non_linked_dir(base) || !non_linked_dir(&scopes) || !non_linked_dir(&candidate) {
            return DeleteOutcome::Failed;
        }
        existing.push((base.clone(), scopes, candidate));
    }
    if existing.is_empty() {
        return DeleteOutcome::Missing;
    }
    let tauri_lock = tauri_scope_lock_dir(roots, dir_name);
    if let Some(tauri_dir) = &tauri_lock
        && dir_in_use(tauri_dir) != ProfileStatus::Available
    {
        return DeleteOutcome::InUse;
    }
    for (_, _, path) in &existing {
        if dir_in_use(path) != ProfileStatus::Available {
            return DeleteOutcome::InUse;
        }
    }
    for (base, scopes, path) in existing {
        // Re-verify non-symlink ancestors and idle immediately before each deletion.
        if !non_linked_dir(&base) || !non_linked_dir(&scopes) || !non_linked_dir(&path) {
            return DeleteOutcome::Failed;
        }
        if dir_in_use(&path) != ProfileStatus::Available
            || tauri_lock
                .as_ref()
                .is_some_and(|dir| dir_in_use(dir) != ProfileStatus::Available)
        {
            return DeleteOutcome::InUse;
        }
        if fs::remove_dir_all(&path).is_err() {
            return DeleteOutcome::Failed;
        }
    }
    DeleteOutcome::Deleted
}

pub(crate) fn delete_profile(id: &str) -> DeleteOutcome {
    let (current_key, _) = current_profile_key();
    let Some(roots) = desktop_roots() else {
        return DeleteOutcome::Failed;
    };
    delete_in_roots(&roots, &current_key, id)
}

pub(crate) fn relaunch() -> bool {
    let (_, pinned) = current_profile_key();
    if pinned {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.env_remove("CODENOMAD_PROFILE")
        .env_remove("CODENOMAD_UPDATE_CHANNEL");
    cmd.spawn().is_ok()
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
        let dev_dir = roots.electron_base.join("scopes/dev-0123456789abcdef");
        let qa_dir = roots.electron_base.join("scopes/qa-1122334455667788");
        fs::create_dir_all(&dev_dir).unwrap();
        fs::create_dir_all(&qa_dir).unwrap();
        fs::write(dev_dir.join("state.json"), b"{\"ok\":true}").unwrap();
        fs::write(qa_dir.join("state.json"), b"{\"qa\":1}").unwrap();

        let listed = list_in_roots(&roots, "dev", true);
        assert_eq!(listed.current.name, "dev");
        assert!(listed.current.size_bytes > 0);
        assert_eq!(listed.profiles.len(), 1);
        assert_eq!(listed.profiles[0].name, "qa");
        assert_eq!(listed.profiles[0].status, ProfileStatus::Available);

        assert_eq!(
            delete_in_roots(&roots, "dev", "scope:dev-0123456789abcdef"),
            DeleteOutcome::Failed
        );
        assert_eq!(
            delete_in_roots(&roots, "dev", "scope:qa-1122334455667788"),
            DeleteOutcome::Deleted
        );
        assert!(!qa_dir.exists());
        assert!(dev_dir.exists());

        // Active Chromium/WebView2/election/running markers must be reported InUse and refused.
        let live_dir = roots.electron_base.join("scopes/live-0011223344556677");
        fs::create_dir_all(&live_dir).unwrap();
        fs::write(live_dir.join("lockfile"), b"").unwrap();
        assert_eq!(dir_in_use(&live_dir), ProfileStatus::InUse);
        assert_eq!(
            delete_in_roots(&roots, "dev", "scope:live-0011223344556677"),
            DeleteOutcome::InUse
        );
        assert!(live_dir.exists());

        let webview_live = roots
            .webview_root
            .join("scopes/wv-0011223344556677/local/EBWebView");
        fs::create_dir_all(&webview_live).unwrap();
        fs::write(webview_live.join("lockfile"), b"").unwrap();
        assert_eq!(
            delete_in_roots(&roots, "dev", "scope:wv-0011223344556677"),
            DeleteOutcome::InUse
        );

        // Electron `client-state/election` participant marker must block deletion (B1).
        let election_dir = roots
            .electron_base
            .join("scopes/el-1234567890abcdef/client-state/election");
        fs::create_dir_all(&election_dir).unwrap();
        fs::write(election_dir.join("participant.1.json"), b"{}").unwrap();
        assert_eq!(
            delete_in_roots(&roots, "dev", "scope:el-1234567890abcdef"),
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
        let listed_tauri = list_in_roots(&roots, "dev", true);
        let mac_entry = listed_tauri
            .profiles
            .iter()
            .find(|p| p.id == "scope:mac-aabbccddeeff0011")
            .expect("mac scope listed");
        assert_eq!(mac_entry.status, ProfileStatus::InUse);
        assert_eq!(
            delete_in_roots(&roots, "dev", "scope:mac-aabbccddeeff0011"),
            DeleteOutcome::InUse
        );
        assert!(tauri_scope_electron.exists());

        // Unrecognized directories inside scopes/ must be ignored on list and refused on delete (M4).
        let backup_dir = roots.electron_base.join("scopes/backup");
        fs::create_dir_all(&backup_dir).unwrap();
        fs::write(backup_dir.join("keep.txt"), b"keep").unwrap();
        let listed_with_backup = list_in_roots(&roots, "dev", true);
        assert!(
            listed_with_backup
                .profiles
                .iter()
                .all(|p| p.name != "backup")
        );
        assert_eq!(
            delete_in_roots(&roots, "dev", "scope:backup"),
            DeleteOutcome::Failed
        );
        assert!(backup_dir.exists());

        assert_eq!(
            delete_in_roots(&roots, "dev", "scope:C:evil"),
            DeleteOutcome::Failed
        );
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
