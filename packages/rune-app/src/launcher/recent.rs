//! Presentation and aggregation helpers for recent tabs on the New tab home view.
//! Mirrors `packages/ui/src/lib/recent-folder-display.ts`.
use crate::{State, strings};
use rune_theme_codenomad::catalogue;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RecentKind {
    Device(super::device_tabs::Target),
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
    pub(crate) fn can_seed_clone(&self) -> bool {
        matches!(&self.kind, RecentKind::Folder)
            || matches!(&self.kind, RecentKind::Device(t) if !t.sidecar && t.profile.is_empty())
    }

    pub(crate) fn row_key(&self) -> String {
        match &self.kind {
            RecentKind::Folder => match &self.project_id {
                Some(id) => format!("project-{id}"),
                None => recent_row_key(&self.path),
            },
            RecentKind::SideCar(sidecar) => sidecar_row_key(&sidecar.id),
            RecentKind::Device(t) => format!("device-recent-{}", t.key),
        }
    }

    pub(crate) fn open_badge_key(&self) -> String {
        match &self.kind {
            RecentKind::Folder => open_badge_key(&self.path),
            RecentKind::SideCar(sidecar) => sidecar_open_badge_key(&sidecar.id),
            RecentKind::Device(t) => format!("device-open-{}", t.key),
        }
    }

    pub(crate) fn menu_key(&self) -> String {
        match &self.kind {
            RecentKind::Folder => path_menu_key(&self.path),
            RecentKind::SideCar(sidecar) => sidecar_menu_key(&sidecar.id),
            RecentKind::Device(t) => format!("device-actions-{}", t.key),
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

pub(crate) fn normalize_folder_key(path: &str) -> String {
    if path.trim().is_empty() {
        return String::new();
    }
    let bytes = path.as_bytes();
    let is_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if is_drive || path.starts_with("\\\\") {
        let stripped = path.trim_end_matches(['/', '\\']);
        if stripped.is_empty() {
            return "\\".to_owned();
        }
        if is_drive && stripped.len() == 2 {
            return format!("{stripped}\\").to_ascii_lowercase();
        }
        stripped.replace('/', "\\").to_ascii_lowercase()
    } else {
        let stripped = path.trim_end_matches('/');
        if stripped.is_empty() {
            return "/".to_owned();
        }
        stripped.to_owned()
    }
}

fn path_hash(path: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in normalize_folder_key(path).bytes() {
        hash ^= u64::from(byte);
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

pub(crate) use crate::workspace::now_epoch_ms;

fn path_index_key(path: &str) -> Option<(bool, String)> {
    codenomad_client::server_path_comparison_key(path)
        .map(|key| (path.starts_with('/'), key.into_owned()))
}

pub(crate) fn collect_recent_entries(s: &State) -> Vec<RecentEntry> {
    let Some(l) = s.screen.launcher() else {
        return Vec::new();
    };
    let settings_recents =
        crate::settings::decode_recent_folders(super::current_recent_rows(s).unwrap_or_default());
    // The selected server owns the list and names. Tabs only supply badges and exclusions.
    let mut excluded: HashSet<_> = crate::workspace::hidden_temporary_recent_folders(s)
        .into_iter()
        .filter_map(|path| path_index_key(&path))
        .collect();
    let mut live = HashMap::new();
    for project in &l.projects {
        let Some(key) = path_index_key(&project.path) else {
            continue;
        };
        if project.temporary {
            excluded.insert(key);
        } else {
            live.entry(key).or_insert(&project.id);
        }
    }
    let mut open = HashMap::new();
    for (folder, _, temporary, tab) in crate::workspace::workspace_recent_folders(s) {
        let Some(key) = path_index_key(&folder) else {
            continue;
        };
        if temporary {
            excluded.insert(key);
        } else if let Some(tab) = tab {
            open.entry(key).or_insert(tab);
        }
    }
    let mut entries = Vec::with_capacity(settings_recents.len());
    for (path, last_accessed, name) in settings_recents {
        let key = path_index_key(&path);
        let open_tab_key = key.as_ref().and_then(|key| open.remove(key));
        let project_id = key.as_ref().and_then(|key| live.remove(key)).cloned();
        if key.is_some_and(|key| !excluded.insert(key)) {
            continue;
        }
        entries.push(RecentEntry {
            kind: RecentKind::Folder,
            display_name: project_display_name(&path, name.as_deref()),
            display_path: display_path(&path),
            path,
            open_elsewhere: open_tab_key.is_none() && project_id.is_some(),
            open_tab_key,
            project_id,
            last_accessed,
        });
    }

    if let Some(backend) = super::remote_sidecars::browsed_server(l) {
        let times = super::remote_recents::sidecar_times(l, backend);
        for sidecar in super::remote_sidecars::display_items(l) {
            let Some(&time) = times.get(&sidecar.id) else {
                continue;
            };
            entries.push(RecentEntry {
                kind: RecentKind::SideCar(sidecar.clone()),
                path: sidecar.id.clone(),
                display_name: sidecar.name.clone(),
                display_path: strings::t("folderSelection.recent.sidecar").to_owned(),
                open_tab_key: crate::workspace::open_tab_for_remote_sidecar(
                    s,
                    backend,
                    &sidecar.id,
                ),
                open_elsewhere: false,
                project_id: None,
                last_accessed: Some(time),
            });
        }
    } else if super::sidecars_supported(l) {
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
            for (id, ts) in ordered_recent {
                if l.removed_sidecar_recents.contains(&id) {
                    continue;
                }
                let Some(sidecar) = configured.get(&id) else {
                    continue;
                };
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
        }
    }

    let shown = super::device_tabs::shown(s, l);
    if !shown.is_empty() && !shown.iter().any(|id| id == "computer") {
        entries.clear();
    }
    for id in &shown {
        super::device_tabs::append(s, l, &mut entries, Some(id));
    }
    // Sort newest-accessed entries first; entries without a timestamp preserve insertion order.
    entries.sort_by(|a, b| match (a.last_accessed, b.last_accessed) {
        (Some(ta), Some(tb)) => tb.cmp(&ta),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
    if shown.len() > 1 {
        merge_shown_devices(&mut entries);
    }

    entries
}

/// Keeps the latest opening of a tab that several shown devices list.
fn merge_shown_devices(entries: &mut Vec<RecentEntry>) {
    let mut seen: HashMap<_, usize> = HashMap::with_capacity(entries.len());
    let mut kept: Vec<RecentEntry> = Vec::with_capacity(entries.len());
    for entry in entries.drain(..) {
        let (profile, sidecar) = match &entry.kind {
            RecentKind::Device(target) => (target.profile.clone(), target.sidecar),
            RecentKind::Folder => (String::new(), false),
            RecentKind::SideCar(_) => (String::new(), true),
        };
        let path = (!sidecar).then(|| path_index_key(&entry.path)).flatten();
        let path = path.unwrap_or_else(|| (false, entry.path.clone()));
        match seen.entry((profile, sidecar, path)) {
            std::collections::hash_map::Entry::Occupied(first) => {
                let first = &mut kept[*first.get()];
                first.open_elsewhere |= entry.open_elsewhere && first.open_tab_key.is_none();
            }
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(kept.len());
                kept.push(entry);
            }
        }
    }
    *entries = kept;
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
    fn device_badge_and_rename_follow_the_restored_server_identity() {
        for backend in ["web", "external"] {
            let mut s = init();
            let mut ui = workspace::Ui::new();
            let mut snapshot = ui.snapshot();
            let tab = |server| {
                workspace::Tab::Workspace(blank_workspace(Some(backend), server, "/repo", false))
            };
            snapshot.tabs = vec![
                tab(Some("old")),
                tab(None),
                tab(Some("new")),
                workspace::Tab::Workspace(blank_workspace(None, None, "/local", false)),
            ];
            ui.fixture_hydrate(snapshot);
            ui.fixture_ready();
            assert_eq!(ui.device_tab_key("", "other", "/repo", false), None);
            assert_eq!(
                ui.device_tab_key("", "new", "/local", false).as_deref(),
                Some("tab-3")
            );
            let key = ui.device_tab_key("", "new", "/repo", false).unwrap();
            assert_eq!(key, "tab-2");
            s.workspace = Some(ui);
            assert!(workspace::rename_tab(&mut s, &key, "Current"));
            assert_eq!(
                workspace::tab_rename_seed(&s, &key).as_deref(),
                Some("Current")
            );
            assert_eq!(
                workspace::tab_rename_seed(&s, "tab-0").as_deref(),
                Some("repo")
            );
            assert_eq!(
                workspace::tab_rename_seed(&s, "tab-1").as_deref(),
                Some("repo")
            );
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn selection_remove_shortcut_preserves_closed_draft() {
        let mut s = init();
        let mut launcher = crate::launcher::Launcher::fixture();
        let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        launcher.connection = Some(backend.clone());
        launcher.server_id = Some("srv".into());
        s.screen = crate::Screen::Launcher(Box::new(launcher));
        let mut closed = blank_workspace(Some("external"), Some("srv"), "/repo", false);
        closed.drafts.insert("ses-a".into(), "unsent".into());
        let mut ui = workspace::Ui::new();
        ui.fixture_ready();
        ui.fixture_push_closed(closed, false);
        crate::settings::fixture_state(
            &mut s,
            serde_json::json!({"recentFolders":[{"path":"/repo"}]}),
        );
        s.workspace = Some(ui);

        assert_eq!(collect_recent_entries(&s).len(), 1);
        crate::launcher::remove_recent(&mut s, "/repo", &mut rune::Tx::default());
        assert!(collect_recent_entries(&s).is_empty());

        let project = crate::catalog::Project {
            id: "reopened".into(),
            path: "/repo".into(),
            temporary: false,
        };
        workspace::opened(&mut s, &project);
        backend.workspace = project.id;
        backend.session = "ses-a".into();
        assert_eq!(workspace::bound(&mut s, &backend), "unsent");
    }

    const NEIGHBORS: [&str; 3] = ["/repo", "/repo ", r"/repo\"];

    #[test]
    fn folder_paths_saved_recents_keep_each_reopen_target() {
        let mut s = init();
        s.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
        crate::settings::fixture_state(
            &mut s,
            serde_json::json!({"recentFolders": [
                {"path": "/repo", "lastAccessed": 3},
                {"path": "/repo ", "lastAccessed": 2},
                {"path": r"/repo\", "lastAccessed": 1},
                {"path": "   "}, {"path": ""}
            ]}),
        );
        let entries = collect_recent_entries(&s);
        let targets: Vec<_> = entries.iter().map(|entry| entry.path.as_str()).collect();
        assert_eq!(targets, NEIGHBORS);
    }

    #[test]
    fn folder_paths_recent_actions_distinguish_posix_neighbors() {
        for key in [path_menu_key, recent_row_key, open_badge_key] {
            let keys = NEIGHBORS.map(key);
            let distinct: std::collections::HashSet<_> = keys.iter().collect();
            assert_eq!(distinct.len(), NEIGHBORS.len(), "{keys:?}");
            assert_eq!(key("/repo/"), key("/repo"));
            assert_eq!(key(r"\\Server\Share\Repo\"), key(r"\\server\share\repo"));
            assert_ne!(key(r"\\server\share"), key("//server/share"));
        }
    }

    #[test]
    fn folder_paths_quick_launcher_keeps_posix_neighbors() {
        let keys = NEIGHBORS.map(normalize_folder_key);
        assert_eq!(keys, NEIGHBORS);
        assert_eq!(normalize_folder_key(r"/repo\/"), r"/repo\");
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
            blank_workspace(Some("external"), Some("home-srv"), "/only-in-window", false),
            false,
        );
        let mut renamed =
            blank_workspace(Some("external"), Some("home-srv"), "/repos/normal", false);
        renamed.project_name = Some("Old name in this window".into());
        ui.fixture_push_closed(renamed, false);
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
        assert_eq!(entries[0].display_name, "normal");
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
