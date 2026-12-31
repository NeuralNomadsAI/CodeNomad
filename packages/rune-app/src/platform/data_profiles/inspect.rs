//! Filesystem inspection, size accounting, lock probing and scope-name parsing
//! for desktop data profiles.
#[cfg(not(mobile))]
use super::presence;
use super::{ProfileStatus, Roots};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_SIZE_ENTRIES: usize = 20_000;
const MAX_SIZE_DEPTH: usize = 32;

const LOCK_FILES: [&str; 4] = [
    "client-state.primary.lock",
    "client-state.registration.lock",
    "lockfile",
    "SingletonLock",
];
const MARKER_PREFIXES: [&str; 2] = [".codenomad.running.", "client-state.running."];
const TAURI_SCOPE_PREFIX: &str = "ai.neuralnomads.codenomad.client.scope.s";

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

pub(super) fn non_linked_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !linked(&m))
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

pub(super) fn measure_dir(root: &Path) -> (u64, bool, Option<u64>, Option<u64>) {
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

pub(super) fn measure_default_profile(roots: &Roots) -> (u64, bool, Option<u64>, Option<u64>) {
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

pub(super) fn combine_status(left: ProfileStatus, right: ProfileStatus) -> ProfileStatus {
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
pub(super) fn dir_in_use(dir: &Path) -> ProfileStatus {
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
        dir.join("sidecars/direct-v1"),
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

pub(super) fn parse_scope_dir_name(name: &str) -> Option<&str> {
    parse_scope_dir_parts(name).map(|(key, _)| key)
}

pub(super) fn tauri_scope_lock_dir(roots: &Roots, dir_name: &str) -> Option<PathBuf> {
    let (_, suffix) = parse_scope_dir_parts(dir_name)?;
    Some(
        roots
            .tauri_data_parent
            .join(format!("{TAURI_SCOPE_PREFIX}{suffix}")),
    )
}

pub(super) fn rune_scope_status(roots: &Roots, name: &str) -> ProfileStatus {
    #[cfg(not(mobile))]
    if let Err(status) = presence::idle_windows(&roots.rune_state_root().join(name), false) {
        return status;
    }
    rune_lock_status(roots, name)
}

pub(super) fn rune_lock_status(roots: &Roots, name: &str) -> ProfileStatus {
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

pub(super) fn matches_scope(scope: Option<&str>, name: &str) -> bool {
    scope.is_some_and(|scope| matches_entry_name(scope, name))
}

pub(super) fn rune_scope_recorded(root: &Path, name: &str) -> bool {
    // Standalone connections use remote-<hash> without either local profile lock.
    ["host.lock", "profile.lock"]
        .iter()
        .any(|suffix| root.join(format!("{name}.{suffix}")).is_file())
}

pub(super) fn lock_status(status: Option<bool>) -> ProfileStatus {
    match status {
        Some(false) => ProfileStatus::Available,
        Some(true) => ProfileStatus::InUse,
        None => ProfileStatus::Unknown,
    }
}

pub(super) fn scope_key_from_dir_name(name: &str) -> String {
    parse_scope_dir_name(name).unwrap_or(name).to_owned()
}
