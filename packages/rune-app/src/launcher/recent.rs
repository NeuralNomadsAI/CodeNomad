//! Presentation and aggregation helpers for recent tabs on the New tab home view.
//! Mirrors `packages/ui/src/lib/recent-folder-display.ts`.
use crate::{State, strings};
use codenomad_client::same_server_path;
use rune_theme_codenomad::catalogue;
use std::borrow::Cow;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RecentEntry {
    pub path: String,
    pub display_name: String,
    pub display_path: String,
    pub open_tab_key: Option<String>,
    pub open_elsewhere: bool,
    pub project_id: Option<String>,
    pub last_accessed: Option<u64>,
}

fn looks_like_windows_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
    {
        return true;
    }
    if let Some(rest) = value.strip_prefix("\\\\") {
        let mut parts = rest.split('\\');
        return parts.next().is_some_and(|s| !s.is_empty())
            && parts.next().is_some_and(|s| !s.is_empty());
    }
    false
}

pub(crate) fn split_folder_path(raw: &str) -> (Cow<'_, str>, &str) {
    if raw.is_empty() {
        return (Cow::Borrowed(""), "");
    }
    let is_windows = looks_like_windows_path(raw);
    let trimmed = raw.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return (Cow::Borrowed(raw), "");
    }
    if is_windows
        && trimmed.len() == 2
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && trimmed.as_bytes()[1] == b':'
    {
        // Normalize Windows drive roots like "C:/" or "C:\" to "C:\".
        return (Cow::Owned(format!("{trimmed}\\")), "");
    }
    let last_slash = trimmed.rfind('/');
    let last_backslash = is_windows.then(|| trimmed.rfind('\\')).flatten();
    let last_sep = match (last_slash, last_backslash) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    let Some(sep) = last_sep else {
        return (Cow::Borrowed(trimmed), "");
    };
    let base = &trimmed[sep + 1..];
    let dir = &trimmed[..sep];
    (
        Cow::Borrowed(if base.is_empty() { trimmed } else { base }),
        dir,
    )
}

pub(crate) fn project_display_name(path: &str, custom_name: Option<&str>) -> String {
    if let Some(name) = custom_name.map(str::trim).filter(|n| !n.is_empty()) {
        return name.to_owned();
    }
    split_folder_path(path).0.into_owned()
}

/// Abbreviates the user's home directory to `~` on macOS, Linux and Windows.
pub(crate) fn display_path(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("/Users/") {
        return abbreviate_home(path, rest, '/');
    }
    if let Some(rest) = path.strip_prefix("/home/") {
        return abbreviate_home(path, rest, '/');
    }
    let bytes = path.as_bytes();
    if bytes.len() >= 9 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        if let Some(rest) = path[2..].strip_prefix("\\Users\\") {
            return abbreviate_home(path, rest, '\\');
        }
        if let Some(rest) = path[2..].strip_prefix("/Users/") {
            return abbreviate_home(path, rest, '/');
        }
    }
    path.to_owned()
}

fn abbreviate_home(original: &str, after_users: &str, sep: char) -> String {
    if after_users.is_empty() || after_users.starts_with(sep) {
        return original.to_owned();
    }
    match after_users.find(sep) {
        Some(index) => format!("~{}", &after_users[index..]),
        None => "~".into(),
    }
}

fn path_hash(path: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    let is_windows = looks_like_windows_path(path);
    let trimmed = path.trim().trim_end_matches(['/', '\\']);
    for byte in trimmed.bytes() {
        let normalized = if is_windows {
            if byte == b'/' {
                b'\\'
            } else {
                byte.to_ascii_lowercase()
            }
        } else {
            byte
        };
        hash ^= u64::from(normalized);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Stable action-menu key derived from a folder path so list reordering never retargets another row.
pub(crate) fn path_menu_key(path: &str) -> String {
    format!("recent-actions-{:016x}", path_hash(path))
}

/// Stable primary row key for recent folders without a server project id.
pub(crate) fn recent_row_key(path: &str) -> String {
    format!("recent-project-{:016x}", path_hash(path))
}

/// Stable OPEN-badge button key derived from a folder path.
pub(crate) fn open_badge_key(path: &str) -> String {
    format!("recent-open-{:016x}", path_hash(path))
}

pub(crate) fn format_relative_time(timestamp_ms: u64, now_ms: u64) -> String {
    let elapsed_secs = now_ms.saturating_sub(timestamp_ms) / 1000;
    let minutes = elapsed_secs / 60;
    let hours = minutes / 60;
    let days = hours / 24;
    let locale = strings::locale();
    if days > 0 {
        let count = days.to_string();
        catalogue::format(locale, "time.relative.daysAgoShort", &[("count", &count)])
    } else if hours > 0 {
        let count = hours.to_string();
        catalogue::format(locale, "time.relative.hoursAgoShort", &[("count", &count)])
    } else if minutes > 0 {
        let count = minutes.to_string();
        catalogue::format(
            locale,
            "time.relative.minutesAgoShort",
            &[("count", &count)],
        )
    } else {
        strings::t("time.relative.justNow").to_owned()
    }
}

pub(crate) fn format_item_count(count: usize) -> String {
    let key = if count == 1 {
        "newTab.items.one"
    } else {
        "newTab.items.other"
    };
    let rendered = count.to_string();
    catalogue::format(strings::locale(), key, &[("count", &rendered)])
}

/// Formats the bottom version pill like Solid's `VersionPill`: `App <v> · UI <v> (<source>)`.
pub(crate) fn format_version_pill(meta: &super::VersionMeta) -> Option<String> {
    let locale = strings::locale();
    let mut parts = Vec::new();
    if let Some(version) = meta.server_version.as_deref() {
        parts.push(catalogue::format(
            locale,
            "versionPill.appWithVersion",
            &[("version", version)],
        ));
    }
    let ui_source = meta
        .ui_source
        .as_deref()
        .filter(|source| !source.eq_ignore_ascii_case("missing"));
    if meta.ui_version.is_some() || ui_source.is_some() {
        let mut ui = match meta.ui_version.as_deref() {
            Some(version) => {
                catalogue::format(locale, "versionPill.uiWithVersion", &[("version", version)])
            }
            None => strings::t("versionPill.ui").to_owned(),
        };
        if let Some(source) = ui_source {
            ui.push_str(&catalogue::format(
                locale,
                "versionPill.source",
                &[("source", source)],
            ));
        }
        parts.push(ui);
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Whether a recent tab matches a search query, by name or path, ignoring case.
pub(crate) fn matches_query(query: &str, fields: &[&str]) -> bool {
    let needle = query.trim().to_lowercase();
    needle.is_empty()
        || fields
            .iter()
            .any(|field| field.to_lowercase().contains(&needle))
}

pub(crate) fn now_epoch_ms() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now().max(0.0) as u64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    }
}

fn path_index_key(path: &str) -> Option<(bool, String)> {
    codenomad_client::server_path_comparison_key(path)
        .map(|key| (path.starts_with('/'), key.into_owned()))
}

pub(crate) fn collect_recent_entries(s: &State) -> Vec<RecentEntry> {
    let Some(l) = s.screen.launcher() else {
        return Vec::new();
    };
    let settings_recents = if l.saved_server.is_some() {
        crate::settings::decode_recent_folders(super::current_recent_rows(s).unwrap_or_default())
    } else {
        crate::settings::recent_folders(s)
    };
    let workspace_recents = crate::workspace::workspace_recent_folders(s);

    let removed_keys: std::collections::HashSet<(bool, String)> = l
        .removed_recents
        .iter()
        .filter_map(|p| path_index_key(p))
        .collect();
    let mut custom_names_by_key: std::collections::HashMap<(bool, String), &str> =
        std::collections::HashMap::with_capacity(l.custom_names.len());
    for (p, name) in &l.custom_names {
        if let Some(key) = path_index_key(p) {
            custom_names_by_key.entry(key).or_insert(name.as_str());
        }
    }
    let mut live_projects_by_key: std::collections::HashMap<(bool, String), (&str, bool)> =
        std::collections::HashMap::with_capacity(l.projects.len());
    for p in &l.projects {
        if let Some(key) = path_index_key(&p.path) {
            live_projects_by_key
                .entry(key)
                .and_modify(|(_, temp)| *temp |= p.temporary)
                .or_insert((p.id.as_str(), p.temporary));
        }
    }
    let mut ws_by_key: std::collections::HashMap<(bool, String), (Option<&str>, Option<&str>, bool)> =
        std::collections::HashMap::with_capacity(workspace_recents.len());
    for (folder, name, temporary, open_tab_key) in &workspace_recents {
        if let Some(key) = path_index_key(folder) {
            ws_by_key
                .entry(key)
                .and_modify(|(existing_name, existing_tab, existing_temp)| {
                    if existing_name.is_none() {
                        *existing_name = name.as_deref();
                    }
                    if existing_tab.is_none() {
                        *existing_tab = open_tab_key.as_deref();
                    }
                    *existing_temp |= *temporary;
                })
                .or_insert((name.as_deref(), open_tab_key.as_deref(), *temporary));
        }
    }

    let mut entries: Vec<RecentEntry> = Vec::with_capacity(settings_recents.len());
    let mut entry_index: std::collections::HashMap<(bool, String), usize> =
        std::collections::HashMap::with_capacity(settings_recents.len());
    let resolve_name =
        |key: Option<&(bool, String)>, path: &str, ws_name: Option<&str>, saved_name: Option<&str>| {
            let local = key.and_then(|k| custom_names_by_key.get(k).copied());
            let explicit = local
                .or(ws_name)
                .or(saved_name)
                .map(str::trim)
                .filter(|n| !n.is_empty());
            if let Some(name) = explicit {
                return name.to_owned();
            }
            project_display_name(path, None)
        };

    let mut upsert = |path: &str,
                      key: Option<(bool, String)>,
                      ws_name: Option<&str>,
                      saved_name: Option<&str>,
                      open_tab_key: Option<String>,
                      project_id: Option<String>,
                      last_accessed: Option<u64>| {
        if path.trim().is_empty()
            || key
                .as_ref()
                .is_some_and(|k| removed_keys.contains(k))
        {
            return;
        }
        let has_live_project = project_id.is_some()
            || key
                .as_ref()
                .is_some_and(|k| live_projects_by_key.contains_key(k));
        let existing_idx = key
            .as_ref()
            .and_then(|k| entry_index.get(k).copied())
            .or_else(|| entries.iter().position(|e| same_server_path(&e.path, path)));
        if let Some(idx) = existing_idx {
            let existing = &mut entries[idx];
            if existing.open_tab_key.is_none() {
                existing.open_tab_key = open_tab_key;
            }
            if existing.project_id.is_none() {
                existing.project_id = project_id;
            }
            if existing.last_accessed.is_none() {
                existing.last_accessed = last_accessed;
            }
            existing.open_elsewhere = existing.open_tab_key.is_none() && has_live_project;
            if ws_name.is_some() || saved_name.is_some() {
                existing.display_name =
                    resolve_name(key.as_ref(), &existing.path, ws_name, saved_name);
            }
            return;
        }
        let open_elsewhere = open_tab_key.is_none() && has_live_project;
        let idx = entries.len();
        entries.push(RecentEntry {
            path: path.to_owned(),
            display_name: resolve_name(key.as_ref(), path, ws_name, saved_name),
            display_path: display_path(path),
            open_tab_key,
            open_elsewhere,
            project_id,
            last_accessed,
        });
        if let Some(k) = key {
            entry_index.insert(k, idx);
        }
    };

    // 1. Server-persisted recent folders (authoritative order, timestamps, and projectName).
    for (path, last_accessed, saved_name) in &settings_recents {
        let key = path_index_key(path);
        let ws_match = key.as_ref().and_then(|k| ws_by_key.get(k).copied());
        let live_match = key.as_ref().and_then(|k| live_projects_by_key.get(k).copied());
        if ws_match.is_some_and(|(_, _, temp)| temp)
            || live_match.is_some_and(|(_, temp)| temp)
            || (key.is_none() && crate::workspace::temporary_recent_folder(s, path))
        {
            continue;
        }
        let open_tab = ws_match
            .and_then(|(_, tab, _)| tab.map(str::to_owned))
            .or_else(|| {
                if key.is_none() {
                    crate::workspace::open_tab_for_folder(s, path)
                } else {
                    None
                }
            });
        let ws_name = ws_match.and_then(|(name, _, _)| name);
        upsert(
            path,
            key,
            ws_name,
            saved_name.as_deref(),
            open_tab,
            live_match.map(|(id, _)| id.to_owned()),
            *last_accessed,
        );
    }

    // 2. Open and recently closed workspace tabs in this window.
    //    Server instances opened elsewhere only mark matching saved recents.
    for (folder, name, temporary, open_tab_key) in &workspace_recents {
        let key = path_index_key(folder);
        let live_match = key.as_ref().and_then(|k| live_projects_by_key.get(k).copied());
        if *temporary
            || key
                .as_ref()
                .and_then(|k| ws_by_key.get(k))
                .is_some_and(|(_, _, temp)| *temp)
            || live_match.is_some_and(|(_, temp)| temp)
        {
            continue;
        }
        upsert(
            folder,
            key,
            name.as_deref(),
            None,
            open_tab_key.clone(),
            live_match.map(|(id, _)| id.to_owned()),
            None,
        );
    }

    // Sort newest-accessed entries first; entries without a timestamp preserve insertion order.
    entries.sort_by(|a, b| match (a.last_accessed, b.last_accessed) {
        (Some(ta), Some(tb)) => tb.cmp(&ta),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });

    entries
}
