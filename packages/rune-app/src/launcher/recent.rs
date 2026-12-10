//! Presentation and aggregation helpers for recent tabs on the New tab home view.
//! Mirrors `packages/ui/src/lib/recent-folder-display.ts`.
use crate::{State, strings};
use rune_theme_codenomad::catalogue;
use std::borrow::Cow;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RecentKind {
    Folder,
    SideCar(codenomad_client::sidecars::SideCar),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RecentEntry {
    pub kind: RecentKind,
    pub path: String,
    pub display_name: String,
    pub display_path: String,
    pub open_tab_key: Option<String>,
    pub open_elsewhere: bool,
    pub project_id: Option<String>,
    pub last_accessed: Option<u64>,
}

impl RecentEntry {
    pub(crate) fn is_folder(&self) -> bool {
        matches!(self.kind, RecentKind::Folder)
    }

    pub(crate) fn row_key(&self) -> String {
        match &self.kind {
            RecentKind::Folder => match &self.project_id {
                Some(id) => format!("project-{id}"),
                None => recent_row_key(&self.path),
            },
            RecentKind::SideCar(sidecar) => sidecar_row_key(&sidecar.id),
        }
    }

    pub(crate) fn open_badge_key(&self) -> String {
        match &self.kind {
            RecentKind::Folder => open_badge_key(&self.path),
            RecentKind::SideCar(sidecar) => sidecar_open_badge_key(&sidecar.id),
        }
    }

    pub(crate) fn menu_key(&self) -> String {
        match &self.kind {
            RecentKind::Folder => path_menu_key(&self.path),
            RecentKind::SideCar(sidecar) => sidecar_menu_key(&sidecar.id),
        }
    }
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

/// Stable action-menu key for a recent SideCar row.
pub(crate) fn sidecar_menu_key(id: &str) -> String {
    format!("recent-sidecar-actions-{id}")
}

/// Stable primary row key for a recent SideCar row.
pub(crate) fn sidecar_row_key(id: &str) -> String {
    format!("recent-sidecar-{id}")
}

/// Stable OPEN-badge button key for a recent SideCar row.
pub(crate) fn sidecar_open_badge_key(id: &str) -> String {
    format!("recent-sidecar-open-{id}")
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
    let mut ws_by_key: std::collections::HashMap<
        (bool, String),
        (Option<&str>, Option<&str>, bool),
    > = std::collections::HashMap::with_capacity(workspace_recents.len());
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

    let hidden_temp_keys: std::collections::HashSet<(bool, String)> =
        crate::workspace::hidden_temporary_recent_folders(s)
            .into_iter()
            .filter_map(|p| path_index_key(&p))
            .collect();

    let mut entries: Vec<RecentEntry> = Vec::with_capacity(settings_recents.len());
    let mut entry_index: std::collections::HashMap<(bool, String), usize> =
        std::collections::HashMap::with_capacity(settings_recents.len());
    let resolve_name = |key: Option<&(bool, String)>,
                        path: &str,
                        ws_name: Option<&str>,
                        saved_name: Option<&str>| {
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
        if path.trim().is_empty() || key.as_ref().is_some_and(|k| removed_keys.contains(k)) {
            return;
        }
        let has_live_project = project_id.is_some()
            || key
                .as_ref()
                .is_some_and(|k| live_projects_by_key.contains_key(k));
        let existing_idx = key.as_ref().and_then(|k| entry_index.get(k).copied());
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
            kind: RecentKind::Folder,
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
        let live_match = key
            .as_ref()
            .and_then(|k| live_projects_by_key.get(k).copied());
        if ws_match.is_some_and(|(_, _, temp)| temp)
            || live_match.is_some_and(|(_, temp)| temp)
            || key.as_ref().is_some_and(|k| hidden_temp_keys.contains(k))
        {
            continue;
        }
        let open_tab = ws_match.and_then(|(_, tab, _)| tab.map(str::to_owned));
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
        let live_match = key
            .as_ref()
            .and_then(|k| live_projects_by_key.get(k).copied());
        if *temporary
            || key
                .as_ref()
                .and_then(|k| ws_by_key.get(k))
                .is_some_and(|(_, _, temp)| *temp)
            || live_match.is_some_and(|(_, temp)| temp)
            || key.as_ref().is_some_and(|k| hidden_temp_keys.contains(k))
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

    // 3. Local recent SideCars (only on local Home when the host supports SideCars).
    if super::sidecars_supported(l) {
        let configured: std::collections::HashMap<String, codenomad_client::sidecars::SideCar> =
            crate::settings::sidecars_snapshot(s)
                .into_iter()
                .map(|sidecar| (sidecar.id.clone(), sidecar))
                .collect();
        if !configured.is_empty() {
            let mut open_tabs: std::collections::HashMap<String, String> =
                std::collections::HashMap::new();
            let open_host_sidecars = crate::workspace::open_host_sidecar_tabs(s);
            for (id, tab_key) in &open_host_sidecars {
                open_tabs
                    .entry(id.clone())
                    .or_insert_with(|| tab_key.clone());
            }
            let mut recent_ts: std::collections::HashMap<String, u64> =
                std::collections::HashMap::new();
            for (id, ts) in crate::settings::sidecar_recents(s) {
                recent_ts
                    .entry(id)
                    .and_modify(|existing| *existing = (*existing).max(ts))
                    .or_insert(ts);
            }
            for (id, ts) in &l.local_sidecar_recents {
                recent_ts
                    .entry(id.clone())
                    .and_modify(|existing| *existing = (*existing).max(*ts))
                    .or_insert(*ts);
            }
            let mut ordered_recent: Vec<(String, u64)> = recent_ts.into_iter().collect();
            ordered_recent
                .sort_by(|(id_a, ts_a), (id_b, ts_b)| ts_b.cmp(ts_a).then_with(|| id_a.cmp(id_b)));
            let subtitle = strings::t("folderSelection.recent.sidecar").to_owned();
            let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
            for (id, ts) in ordered_recent {
                if l.removed_sidecar_recents.contains(&id) {
                    continue;
                }
                let Some(sidecar) = configured.get(&id) else {
                    continue;
                };
                seen_ids.insert(id.clone());
                entries.push(RecentEntry {
                    kind: RecentKind::SideCar(sidecar.clone()),
                    path: sidecar.id.clone(),
                    display_name: sidecar.name.clone(),
                    display_path: subtitle.clone(),
                    open_tab_key: open_tabs.get(&sidecar.id).cloned(),
                    open_elsewhere: false,
                    project_id: None,
                    last_accessed: Some(ts),
                });
            }
            for (id, tab_key) in open_host_sidecars.into_iter().rev() {
                if seen_ids.contains(&id) || l.removed_sidecar_recents.contains(&id) {
                    continue;
                }
                let Some(sidecar) = configured.get(&id) else {
                    continue;
                };
                seen_ids.insert(id);
                entries.push(RecentEntry {
                    kind: RecentKind::SideCar(sidecar.clone()),
                    path: sidecar.id.clone(),
                    display_name: sidecar.name.clone(),
                    display_path: subtitle.clone(),
                    open_tab_key: Some(tab_key),
                    open_elsewhere: false,
                    project_id: None,
                    last_accessed: None,
                });
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        init,
        workspace::{self, Workspace},
    };

    fn blank_workspace(
        backend_id: Option<&str>,
        server_id: Option<&str>,
        folder: &str,
        temporary: bool,
    ) -> Workspace {
        Workspace {
            backend_id: backend_id.map(str::to_owned),
            server_id: server_id.map(str::to_owned),
            folder: folder.to_owned(),
            project_name: None,
            temporary,
            occurrence: 0,
            workspace_id: None,
            active_session_id: None,
            drafts: Default::default(),
            attachment_drafts: Default::default(),
            attachment_parts: Default::default(),
            view: Default::default(),
        }
    }

    #[test]
    fn path_index_key_matches_server_path_semantics_and_separates_unc_from_posix() {
        assert_eq!(
            path_index_key(r"D:\CodeNomad\"),
            path_index_key("d:/codenomad")
        );
        assert_eq!(path_index_key(r"C:\"), path_index_key("c:/"));
        assert_eq!(
            path_index_key(r"\\Server\Share\Project\"),
            path_index_key(r"\\server/SHARE/project")
        );
        assert_ne!(
            path_index_key(r"\\server\share"),
            path_index_key("//server/share"),
            "Windows UNC and POSIX double-slash paths must not collide"
        );
        assert_eq!(
            path_index_key("/repos/Alpha/"),
            path_index_key("/repos/Alpha")
        );
        assert_ne!(
            path_index_key("/repos/Alpha"),
            path_index_key("/repos/alpha")
        );
        assert_ne!(path_index_key(r"/work/a\b"), path_index_key("/work/a/b"));
        for invalid in [
            "",
            "   ",
            "relative/path",
            "C:relative",
            r"\rooted",
            r"\\server",
            r"\\.\device",
            r"\\?\C:\project",
            "/bad\0path",
            "/bad\npath",
        ] {
            assert_eq!(
                path_index_key(invalid),
                None,
                "invalid path should not produce an index key: {invalid:?}"
            );
        }
    }

    #[test]
    fn collect_recent_entries_filters_hidden_closed_temporary_workspaces_in_scope() {
        let mut s = init();
        s.screen = crate::screen::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
        if let Some(l) = s.screen.launcher_mut() {
            l.server_id = Some("home-srv".into());
        }
        crate::settings::fixture_state(
            &mut s,
            serde_json::json!({
                "recentFolders": [
                    { "path": "/tmp/hidden-temp", "lastAccessed": 300u64 },
                    { "path": "/repos/normal", "lastAccessed": 200u64 },
                    { "path": "/tmp/foreign-hidden-temp", "lastAccessed": 100u64 }
                ]
            }),
        );
        let mut ui = workspace::Ui::new();
        ui.fixture_ready();
        ui.fixture_push_closed(
            blank_workspace(Some("external"), Some("home-srv"), "/tmp/hidden-temp", true),
            true,
        );
        // Same path on a different server must not hide this host's entry.
        ui.fixture_push_closed(
            blank_workspace(
                Some("external"),
                Some("other-srv"),
                "/tmp/foreign-hidden-temp",
                true,
            ),
            true,
        );
        s.workspace = Some(ui);

        let entries = collect_recent_entries(&s);
        let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, vec!["/repos/normal", "/tmp/foreign-hidden-temp"]);
    }

    #[test]
    fn collect_recent_entries_deduplicates_indexed_paths_and_handles_non_keyed_paths() {
        let mut s = init();
        s.screen = crate::screen::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
        crate::settings::fixture_state(
            &mut s,
            serde_json::json!({
                "recentFolders": [
                    { "path": r"D:\Repos\Alpha\", "lastAccessed": 300u64 },
                    { "path": "d:/repos/alpha", "lastAccessed": 200u64 },
                    { "path": r"\\server\share", "lastAccessed": 150u64 },
                    { "path": "//server/share", "lastAccessed": 140u64 },
                    { "path": "relative/one", "lastAccessed": 120u64 },
                    { "path": "relative/two", "lastAccessed": 110u64 }
                ]
            }),
        );
        let entries = collect_recent_entries(&s);
        let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                r"D:\Repos\Alpha\",
                r"\\server\share",
                "//server/share",
                "relative/one",
                "relative/two",
            ]
        );
    }
}
