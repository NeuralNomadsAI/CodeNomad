//! Profile discovery, listing, next-launch selection and safe scope deletion.
#[cfg(not(mobile))]
use super::presence;
use super::{
    ChooseOutcome, CurrentProfileInfo, DeleteOutcome, OtherProfileInfo, ProfileListing,
    ProfileStatus, Roots, active, display_key,
    inspect::{
        combine_status, dir_in_use, linked, matches_scope, measure_default_profile, measure_dir,
        non_linked_dir, parse_scope_dir_name, rune_lock_status, rune_scope_recorded,
        rune_scope_status, scope_key_from_dir_name, tauri_scope_lock_dir,
    },
    selection::Selection,
};
use codenomad_desktop_webview::{
    DEFAULT_PROFILE_KEY, DEFAULT_PROFILE_NAME, TAURI_STABLE_IDENTIFIER, parse_profile_name,
};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

const MAX_SCOPE_ENTRIES: usize = 512;

pub(super) fn list_in_roots(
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

pub(super) fn delete_in_roots(
    roots: &Roots,
    current_scope: Option<&str>,
    id: &str,
) -> DeleteOutcome {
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
    #[cfg(not(mobile))]
    {
        let server_data_dir = roots.electron_base.join("scopes").join(dir_name);
        if crate::host::runtime::is_server_lock_held(&server_data_dir)
            && !crate::host::runtime::request_graceful_shutdown(
                &server_data_dir,
                std::time::Duration::from_secs(5),
            )
        {
            return DeleteOutcome::InUse;
        }
    }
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

/// Deletes a scope and, once it is gone, the launch-at-login entry of its server data folder,
/// which goes with it when a configuration lived there.
pub(super) fn delete_scope(
    roots: &Roots,
    current_scope: Option<&str>,
    id: &str,
    remove_login_entry: impl FnOnce(&Path),
) -> DeleteOutcome {
    let result = delete_in_roots(roots, current_scope, id);
    if result == DeleteOutcome::Deleted
        && let Some(scope) = id.strip_prefix("scope:")
    {
        remove_login_entry(&roots.electron_base.join("scopes").join(scope));
    }
    result
}

/// The server writes the login entries, so its binary removes a deleted folder's.
fn remove_login_entry(folder: &Path) {
    #[cfg(not(mobile))]
    {
        use std::process::{Command, Stdio};
        let Some(server) = std::env::current_exe()
            .ok()
            .and_then(|exe| crate::host::discover_sibling_server(&exe))
        else {
            return;
        };
        let mut command = Command::new(server);
        command
            .arg("--remove-login-entry")
            .arg(folder)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
        let _ = command.status();
    }
    #[cfg(mobile)]
    let _ = folder;
}

pub(crate) fn delete_profile(id: &str) -> DeleteOutcome {
    let Ok(profile) = active() else {
        return DeleteOutcome::Failed;
    };
    let scope = profile.scope_dir();
    let result = delete_scope(&profile.roots, scope.as_deref(), id, remove_login_entry);
    if result == DeleteOutcome::Deleted
        && let Some(scope) = id.strip_prefix("scope:")
        && let Some(key) = parse_scope_dir_name(scope)
    {
        profile.selection.forget_scope(key, scope);
    }
    result
}
