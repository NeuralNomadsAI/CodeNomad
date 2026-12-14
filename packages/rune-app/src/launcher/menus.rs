use super::{Launcher, saved_server};
use crate::State;
use codenomad_client::bounded;
use rune::Tx;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionRowFocus {
    Main,
    Copy,
    Reload,
    Overflow,
}

pub(crate) fn parse_session_row_focus(focused: &str) -> Option<(&str, SessionRowFocus)> {
    if let Some(id) = focused.strip_prefix("session-copy-") {
        return (!id.is_empty()).then_some((id, SessionRowFocus::Copy));
    }
    if let Some(id) = focused.strip_prefix("session-reload-") {
        return (!id.is_empty()).then_some((id, SessionRowFocus::Reload));
    }
    if let Some(rest) = focused.strip_prefix("session-actions-")
        && let Some(id) = rest.strip_suffix(":trigger")
    {
        return (!id.is_empty()).then_some((id, SessionRowFocus::Overflow));
    }
    if let Some(id) = focused.strip_prefix("session-") {
        if id.is_empty()
            || matches!(
                focused,
                "session-new"
                    | "session-search"
                    | "session-search-toggle"
                    | "session-search-bar"
                    | "session-select-all"
                    | "session-bulk-delete"
                    | "session-selection-clear"
                    | "session-selection-actions"
                    | "session-title"
                    | "session-create"
                    | "session-create-form"
                    | "session-list"
                    | "session-header"
                    | "session-stack"
            )
            || focused.starts_with("session-search-")
            || focused.starts_with("session-row-")
            || focused.starts_with("session-status-")
            || focused.starts_with("session-archived-")
            || focused.starts_with("session-select-")
            || focused.starts_with("session-archive-filter")
            || focused.starts_with("session-sort-filter")
            || focused.starts_with("session-worktree-filter")
            || focused.starts_with("session-filter-")
            || focused.starts_with("session-actions-")
        {
            return None;
        }
        return Some((id, SessionRowFocus::Main));
    }
    None
}

fn session_menu_state(
    s: &mut State,
) -> Option<&mut rune_theme_codenomad::action_menu::State<State>> {
    s.screen.launcher_mut().map(|l| &mut l.session_menu)
}

fn has_known_session(l: &Launcher, id: &str) -> bool {
    l.sessions.iter().any(|r| r.id == id)
        || l.linked.rows.iter().any(|r| r.id == id)
        || l.linked
            .pages
            .as_ref()
            .is_some_and(|pages| pages.rows.iter().any(|r| r.id == id))
        || l.search_results.rows.iter().any(|r| r.id == id)
        || l.connection
            .as_ref()
            .zip(l.project.as_ref())
            .is_some_and(|(backend, project)| backend.session_parent_id(project, id).is_some())
}

pub(crate) fn poll_session_menu(s: &mut State, tx: &mut Tx) -> bool {
    let focused_row = tx
        .focused()
        .and_then(|key| parse_session_row_focus(key).map(|(id, _)| id))
        .filter(|id| {
            s.screen
                .launcher()
                .is_some_and(|l| has_known_session(l, id))
        })
        .map(str::to_owned);
    let mut changed = false;
    if let Some(l) = s.screen.launcher_mut() {
        if l.focused_session_row != focused_row {
            l.focused_session_row = focused_row;
            changed = true;
        }
        if l.hovered_session_row
            .as_deref()
            .is_some_and(|id| !has_known_session(l, id))
        {
            l.hovered_session_row = None;
            changed = true;
        }
    }
    let open = s
        .screen
        .launcher()
        .and_then(|l| l.open_session_menu.clone());
    if let Some((id, opened_on_touch, opened_row_compact)) = open {
        let row_visible = s.screen.launcher().is_some_and(|l| {
            l.connection.is_some()
                && !l.authentication_required
                && l.project.is_some()
                && crate::shell::sidebar_row_visible(s, &id)
        });
        let row_compact =
            opened_row_compact && crate::shell::sidebar_row_has_compact_desktop_trigger(s, &id);
        let compact = opened_on_touch || row_compact || s.shell.floating_sessions().is_some();
        let keep = s.shell.visible(0) && compact && row_visible;
        if !keep {
            let menu_key = format!("session-actions-{id}");
            let focus_in_menu = tx.focused().is_some_and(|key| {
                key == format!("{menu_key}:trigger")
                    || key == format!("{menu_key}:menu")
                    || key.starts_with(&format!("{menu_key}:item:"))
            });
            rune_theme_codenomad::action_menu::clear(s, session_menu_state, &menu_key, tx);
            if let Some(l) = s.screen.launcher_mut() {
                l.open_session_menu = None;
            }
            if s.shell.visible(0) && row_visible && focus_in_menu {
                tx.focus(format!("session-{id}"), tx.focus_visible());
                if let Some(l) = s.screen.launcher_mut() {
                    l.focused_session_row = Some(id);
                }
            }
            changed = true;
        }
    }
    changed | rune_theme_codenomad::action_menu::poll(s, session_menu_state, tx)
}

pub(crate) fn recent_menu_state(
    s: &mut State,
) -> Option<&mut rune_theme_codenomad::action_menu::State<State>> {
    s.screen.launcher_mut().map(|l| &mut l.recent_menu)
}

pub(crate) fn recent_menu_open(s: &State) -> bool {
    s.screen
        .launcher()
        .is_some_and(|l| l.open_recent_menu.is_some())
}

pub(crate) fn dismiss_recent_menu(s: &mut State, tx: &mut Tx) {
    let open = s.screen.launcher().and_then(|l| l.open_recent_menu.clone());
    if let Some(key) = open {
        rune_theme_codenomad::action_menu::clear(s, recent_menu_state, &key, tx);
        if let Some(l) = s.screen.launcher_mut() {
            l.open_recent_menu = None;
        }
    }
}

pub(crate) fn current_recent_rows(s: &State) -> Option<Vec<serde_json::Value>> {
    let l = s.screen.launcher()?;
    l.connection
        .as_ref()
        .and_then(|b| l.recent_writes.iter().find(|q| q.matches(b)))
        .map(|q| q.rows.clone())
        .or_else(|| match &l.saved_server {
            Some(server) => server
                .recent_folders
                .lock()
                .unwrap()
                .as_ref()
                .map(|snapshot| snapshot.folders.clone()),
            None => crate::settings::recent_folders_raw(s),
        })
}

fn same_recent_path(left: &str, right: &str) -> bool {
    codenomad_client::same_server_path(left, right) || left == right
}

fn merge_recent_folders_diff(
    expected: &[serde_json::Value],
    next_rows: &[serde_json::Value],
    mut current: Vec<serde_json::Value>,
) -> Vec<serde_json::Value> {
    fn row_path(row: &serde_json::Value) -> Option<&str> {
        row.get("path").and_then(serde_json::Value::as_str)
    }
    // 1. Propagate removals (present in expected, absent in next_rows).
    for old in expected {
        let Some(old_path) = row_path(old) else {
            continue;
        };
        let still_present = next_rows
            .iter()
            .any(|row| row_path(row).is_some_and(|p| same_recent_path(p, old_path)));
        if !still_present {
            current.retain(|row| !row_path(row).is_some_and(|p| same_recent_path(p, old_path)));
        }
    }
    // 2. Propagate projectName edits and newly added rows.
    let mut additions = Vec::new();
    for next in next_rows {
        let Some(next_path) = row_path(next) else {
            continue;
        };
        // A second spelling can have a different name and timestamp. Only an actual
        // reopen may put a deleted path back; a rename retains the original timestamp.
        if expected.contains(next) {
            continue;
        }
        let mut matches = expected
            .iter()
            .filter(|row| row_path(row).is_some_and(|p| same_recent_path(p, next_path)));
        let prev = matches
            .clone()
            .find(|row| {
                row_path(row) == Some(next_path) && row["lastAccessed"] == next["lastAccessed"]
            })
            .or_else(|| matches.next());
        match prev {
            Some(old) => {
                if next["lastAccessed"] != old["lastAccessed"]
                    && let Some(time) = next["lastAccessed"].as_u64()
                {
                    let mut found = false;
                    for target in current
                        .iter_mut()
                        .filter(|row| row_path(row).is_some_and(|p| same_recent_path(p, next_path)))
                    {
                        found = true;
                        if time > target["lastAccessed"].as_u64().unwrap_or_default() {
                            target["lastAccessed"] = time.into();
                        }
                    }
                    if !found {
                        additions.push(next.clone());
                    }
                }
                if old.get("projectName") != next.get("projectName") {
                    for target in current
                        .iter_mut()
                        .filter(|row| row_path(row).is_some_and(|p| same_recent_path(p, next_path)))
                    {
                        if let Some(obj) = target.as_object_mut() {
                            match next.get("projectName") {
                                Some(name) => {
                                    obj.insert("projectName".into(), name.clone());
                                }
                                None => {
                                    obj.remove("projectName");
                                }
                            }
                        }
                    }
                }
            }
            None => {
                let mut matched_current = false;
                for target in current
                    .iter_mut()
                    .filter(|row| row_path(row).is_some_and(|p| same_recent_path(p, next_path)))
                {
                    matched_current = true;
                    if let Some(obj) = target.as_object_mut() {
                        if let Some(name) = next.get("projectName").filter(|v| !v.is_null()) {
                            obj.insert("projectName".into(), name.clone());
                        }
                        if let Some(next_ts) =
                            next.get("lastAccessed").and_then(serde_json::Value::as_u64)
                            && obj
                                .get("lastAccessed")
                                .and_then(serde_json::Value::as_u64)
                                .is_none_or(|current_ts| next_ts > current_ts)
                        {
                            obj.insert("lastAccessed".into(), next_ts.into());
                        }
                    }
                }
                if !matched_current {
                    additions.push(next.clone());
                }
            }
        }
    }
    if !additions.is_empty() {
        current.splice(0..0, additions);
    }
    trim_recents(&mut current);
    current
}

type Rows = Vec<serde_json::Value>;
type Renames = Vec<(String, Option<String>)>;
use crate::backend::Backend;
use codenomad_client::settings::PatchOutcome;

pub(super) struct RecentWrite {
    backend: Backend,
    saved: Option<saved_server::RecentFolders>,
    sent: Rows,
    rows: Rows,
    pending_names: Renames,
    rx: codenomad_client::Receiver<PatchOutcome>,
}

impl RecentWrite {
    fn queue_name(&mut self, folder: &str, name: Option<&str>) {
        self.pending_names
            .retain(|(path, _)| !same_recent_path(path, folder));
        self.pending_names
            .push((folder.to_owned(), name.map(str::to_owned)));
        set_recent_name(&mut self.rows, folder, name);
    }

    pub(super) fn saved_snapshot(&self, backend: &Backend) -> Option<saved_server::RecentFolders> {
        self.saved
            .as_ref()
            .filter(|_| self.matches(backend))
            .cloned()
    }

    pub(super) fn matches(&self, backend: &Backend) -> bool {
        self.backend.client.same_connection(&backend.client)
            || self.backend.client.same_relay_generation(&backend.client)
    }

    fn start(
        backend: Backend,
        saved: Option<saved_server::RecentFolders>,
        base: Rows,
        rows: Rows,
        names: Renames,
        wake: rune::Waker,
    ) -> Self {
        let (tx, rx) = bounded(1);
        let mut display = rows.clone();
        for (folder, name) in &names {
            set_recent_name(&mut display, folder, name.as_deref());
        }
        let job = Self {
            backend: backend.clone(),
            saved,
            sent: display.clone(),
            rows: display,
            pending_names: Vec::new(),
            rx,
        };
        crate::platform::spawn(async move {
            let result = codenomad_client::settings::mutate_recent_folders(&backend, |current| {
                let mut changed = rows != base;
                if changed {
                    if *current == base {
                        current.clone_from(&rows);
                        trim_recents(current);
                    } else {
                        *current = merge_recent_folders_diff(&base, &rows, std::mem::take(current));
                    }
                }
                for (folder, name) in &names {
                    changed |= set_recent_name(current, folder, name.as_deref());
                }
                changed
            })
            .await;
            let _ = tx.send(result).await;
            wake();
        });
        job
    }
}

fn queue_recent_folders_patch(s: &mut State, rows: Rows) {
    let base = current_recent_rows(s);
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let Some(backend) = l.connection.clone() else {
        return;
    };
    enqueue(l, backend, base, rows);
}

fn enqueue(l: &mut Launcher, backend: Backend, base: Option<Rows>, rows: Rows) {
    if let Some(q) = l.recent_writes.iter_mut().find(|q| q.matches(&backend)) {
        q.rows = rows;
    } else {
        let saved = l
            .saved_server
            .as_ref()
            .filter(|_| {
                l.connection
                    .as_ref()
                    .is_some_and(|b| b.client.same_connection(&backend.client))
            })
            .map(|server| server.recent_folders.clone());
        l.recent_writes.push(RecentWrite::start(
            backend,
            saved,
            base.unwrap_or_default(),
            rows,
            Vec::new(),
            l.wake.clone(),
        ));
    }
}

/// Recent projects kept in the server's history; the launcher filter finds older ones.
const MAX_RECENT_FOLDERS: usize = 200;

fn upsert_recent_row(
    mut rows: Vec<serde_json::Value>,
    folder: &str,
    now_ms: u64,
    custom_name: Option<&str>,
) -> Vec<serde_json::Value> {
    let existing = rows.iter().position(|row| {
        row.get("path")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|path| same_recent_path(path, folder))
    });
    let mut row = existing
        .map(|index| rows.remove(index))
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    row["path"] = folder.into();
    row["lastAccessed"] = now_ms.into();
    if let Some(name) = custom_name.map(str::trim).filter(|name| !name.is_empty()) {
        row["projectName"] = name.into();
    }
    rows.insert(0, row);
    rows
}

fn trim_recents(rows: &mut Rows) {
    if rows.len() > MAX_RECENT_FOLDERS {
        // Stored order may differ from access order: drop the least recently opened.
        rows.sort_by_key(|row| std::cmp::Reverse(row["lastAccessed"].as_u64().unwrap_or(0)));
        rows.drain(MAX_RECENT_FOLDERS..);
    }
}

/// Moves a folder opened on this connection to the front of its recent history, keeping its
/// saved name (or applying `custom_name` when provided).
pub(crate) fn remember_recent(s: &mut State, folder: &str, now_ms: u64) {
    remember_recent_with_name(s, folder, now_ms, None);
}

pub(crate) fn remember_recent_with_name(
    s: &mut State,
    folder: &str,
    now_ms: u64,
    custom_name: Option<&str>,
) {
    if folder.trim().is_empty() {
        return;
    }
    let remote = s
        .screen
        .launcher()
        .is_some_and(|l| l.saved_server.is_some());
    if remote || s.screen.launcher().is_some_and(super::device_tabs::paired) {
        super::device_tabs::remember_folder(s, folder, now_ms, custom_name);
        return;
    }
    let rows = match current_recent_rows(s) {
        Some(rows) => rows,
        None if !crate::settings::state_loaded(s) => Vec::new(),
        None => return,
    };
    // Evict after merging so an eviction isn't an explicit removal.
    let next = upsert_recent_row(rows, folder, now_ms, custom_name);
    queue_recent_folders_patch(s, next);
}

/// Persists a kept primary-host temporary folder to `ui.recentFolders`, even when the user
/// currently has a saved-server tab active (in which case it patches the primary host directly
/// without disturbing the active saved server's recent list).
pub(crate) fn remember_kept_recent(
    s: &mut State,
    backend: &crate::backend::Backend,
    folder: &str,
    now_ms: u64,
    custom_name: Option<&str>,
) {
    if folder.trim().is_empty() {
        return;
    }
    if s.screen.launcher().is_some_and(super::device_tabs::paired) {
        super::device_tabs::remember_kept(s, backend, folder, now_ms, custom_name);
        return;
    }
    if s.screen
        .launcher()
        .is_some_and(|l| l.saved_server.is_none())
    {
        remember_recent_with_name(s, folder, now_ms, custom_name);
        return;
    }
    let base = crate::settings::recent_folders_raw(s);
    if base.is_none() && crate::settings::state_loaded(s) {
        return;
    }
    if let Some(l) = s.screen.launcher_mut() {
        let rows = l
            .recent_writes
            .iter()
            .find(|q| q.matches(backend))
            .map(|q| q.rows.clone())
            .unwrap_or_else(|| base.clone().unwrap_or_default());
        let next = upsert_recent_row(rows, folder, now_ms, custom_name);
        enqueue(l, backend.clone(), base, next.clone());
        crate::settings::update_recent_folders_optimistic(
            s,
            &serde_json::json!({"recentFolders": next}),
        );
    }
}

pub(crate) fn persist_tab_name(s: &mut State, key: &str, name: Option<&str>) {
    let paired = s.screen.launcher().is_some_and(super::device_tabs::paired);
    if let Some(folder) = crate::workspace::tab_folder(s, key) {
        if !paired
            || s.screen
                .launcher()
                .is_some_and(|l| l.saved_server.is_some())
        {
            persist_recent_name(s, &folder, name);
        }
        return;
    }
    let Some((folder, backend, server)) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.inactive_recent_target(key))
    else {
        return;
    };
    let saved = server.map(|server| server.recent_folders.clone());
    let rows = match &saved {
        Some(snapshot) => snapshot
            .lock()
            .unwrap()
            .as_ref()
            .map(|value| value.folders.clone()),
        None => crate::settings::recent_folders_raw(s),
    }
    .unwrap_or_default();
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if saved.is_none()
        && (paired
            || !saved_server::host(l)
                .is_some_and(|host| host.client.same_connection(&backend.client)))
    {
        return;
    }
    enqueue_name(l, backend.clone(), saved, rows, folder, name);
}

// The display snapshot can be missing or stale, even for the active tab.
fn enqueue_name(
    l: &mut Launcher,
    backend: Backend,
    saved: Option<saved_server::RecentFolders>,
    rows: Rows,
    folder: &str,
    name: Option<&str>,
) {
    if let Some(job) = l.recent_writes.iter_mut().find(|q| q.matches(&backend)) {
        job.queue_name(folder, name);
    } else {
        l.recent_writes.push(RecentWrite::start(
            backend,
            saved,
            rows.clone(),
            rows,
            vec![(folder.to_owned(), name.map(str::to_owned))],
            l.wake.clone(),
        ));
    }
}

fn persist_recent_name(s: &mut State, folder: &str, custom_name: Option<&str>) {
    let trimmed = custom_name.map(str::trim).filter(|n| !n.is_empty());
    if folder.trim().is_empty() {
        return;
    }
    let rows = current_recent_rows(s);
    if let Some(l) = s.screen.launcher_mut() {
        l.custom_names
            .retain(|(path, _)| !same_recent_path(path, folder));
        if let Some(name) = trimmed {
            l.custom_names.push((folder.to_owned(), name.to_owned()));
        }
        let Some(backend) = l.connection.clone() else {
            return;
        };
        let saved = l
            .saved_server
            .as_ref()
            .map(|server| server.recent_folders.clone());
        if saved.is_some() || rows.is_some() {
            enqueue_name(l, backend, saved, rows.unwrap_or_default(), folder, trimmed);
        }
    }
}

fn set_recent_name(rows: &mut Rows, folder: &str, trimmed: Option<&str>) -> bool {
    let mut updated = false;
    for row in rows {
        if row
            .get("path")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|path| same_recent_path(path, folder))
            && let Some(obj) = row.as_object_mut()
        {
            match trimmed {
                Some(name) => {
                    let next = serde_json::Value::String(name.to_owned());
                    if obj.get("projectName") != Some(&next) {
                        obj.insert("projectName".into(), next);
                        updated = true;
                    }
                }
                None => {
                    if obj.remove("projectName").is_some() {
                        updated = true;
                    }
                }
            }
        }
    }
    updated
}

pub(crate) fn rename_recent(s: &mut State, folder: &str, raw_name: &str) {
    let trimmed = raw_name.trim();
    if folder.trim().is_empty() || trimmed.is_empty() {
        return;
    }
    crate::workspace::rename_folder(s, folder, trimmed);
    persist_recent_name(s, folder, Some(trimmed));
}

pub(crate) fn remove_recent(s: &mut State, folder: &str, tx: &mut Tx) {
    dismiss_recent_menu(s, tx);
    if let Some(l) = s.screen.launcher_mut() {
        l.custom_names
            .retain(|(path, _)| !same_recent_path(path, folder));
        if !l
            .removed_recents
            .iter()
            .any(|path| same_recent_path(path, folder))
        {
            l.removed_recents.push(folder.to_owned());
        }
    }
    crate::workspace::remove_closed_recent(s, folder);
    if let Some(mut rows) = current_recent_rows(s) {
        let before = rows.len();
        rows.retain(|row| {
            !row.get("path")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|path| same_recent_path(path, folder))
        });
        if rows.len() != before {
            queue_recent_folders_patch(s, rows);
        }
    }
    tx.instant();
}

fn spawn_sidecar_recents_patch(
    s: &mut State,
    changes: serde_json::Map<String, serde_json::Value>,
    notify_on_error: bool,
) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let Some(backend) = saved_server::host(l).cloned() else {
        return;
    };
    let host_client_id = backend.client_id.clone();
    let wake = l.wake.clone();
    let (tx, rx) = bounded(1);
    l.sidecar_recent_save_job = Some((host_client_id, notify_on_error, rx));
    let patch = serde_json::json!({ "sidecarRecents": changes });
    crate::platform::spawn(async move {
        let outcome = codenomad_client::settings::Owner::State
            .patch(&backend, &patch, false)
            .await;
        let _ = tx.send(outcome).await;
        wake();
    });
}

fn queue_sidecar_recents_patch(
    s: &mut State,
    changes: serde_json::Map<String, serde_json::Value>,
    notify_on_error: bool,
) {
    if changes.is_empty() {
        return;
    }
    if s.screen.launcher().and_then(saved_server::host).is_none() {
        return;
    }
    let patch = serde_json::json!({ "sidecarRecents": changes });
    crate::settings::update_sidecar_recents_optimistic(s, &patch);
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.sidecar_recent_save_job.is_some() {
        for (id, value) in changes {
            l.pending_sidecar_recent_patch.insert(id, value);
        }
        l.pending_sidecar_recent_notify |= notify_on_error;
    } else {
        spawn_sidecar_recents_patch(s, changes, notify_on_error);
    }
}

/// Records an opened host SideCar in `ui.sidecarRecents`, matching CN Tauri's `state.yaml`
/// schema (`Record<string, number>`) while keeping the list capped at `MAX_RECENT_FOLDERS`.
pub(crate) fn remember_sidecar_recent(s: &mut State, sidecar_id: &str, now_ms: u64) {
    if s.screen.launcher().is_some_and(super::device_tabs::paired) {
        super::device_tabs::remember_sidecar(s, None, sidecar_id, now_ms);
        return;
    }
    let id = sidecar_id.trim();
    if id.is_empty() {
        return;
    }
    if s.screen.launcher().and_then(saved_server::host).is_none()
        || (crate::settings::state_loaded(s) && crate::settings::sidecar_recents_raw(s).is_none())
    {
        return;
    }
    if let Some(l) = s.screen.launcher_mut() {
        l.removed_sidecar_recents.remove(id);
        l.local_sidecar_recents
            .retain(|(existing, _)| existing != id);
        l.local_sidecar_recents.insert(0, (id.to_owned(), now_ms));
        if l.local_sidecar_recents.len() > MAX_RECENT_FOLDERS {
            l.local_sidecar_recents.drain(MAX_RECENT_FOLDERS..);
        }
    }
    let mut changes = serde_json::Map::new();
    for (overflow_id, _) in crate::settings::sidecar_recents(s)
        .into_iter()
        .filter(|(existing, _)| existing != id)
        .skip(MAX_RECENT_FOLDERS.saturating_sub(1))
    {
        changes.insert(overflow_id, serde_json::Value::Null);
    }
    changes.insert(id.to_owned(), now_ms.into());
    queue_sidecar_recents_patch(s, changes, false);
}

/// Removes a SideCar from `Recent tabs` without modifying its SideCar configuration.
pub(crate) fn remove_sidecar_recent(s: &mut State, sidecar_id: &str, tx: &mut Tx) {
    let id = sidecar_id.trim();
    if id.is_empty() {
        return;
    }
    dismiss_recent_menu(s, tx);
    if let Some(l) = s.screen.launcher_mut().filter(|l| l.saved_server.is_some()) {
        if let Some(backend) = super::remote_sidecars::browsed_server(l).cloned() {
            super::remote_recents::record(l, backend, id, None);
        }
        tx.instant();
        return;
    }
    if crate::settings::sidecar_recents_raw(s).is_some() {
        if let Some(l) = s.screen.launcher_mut() {
            l.local_sidecar_recents
                .retain(|(existing, _)| existing != id);
            l.removed_sidecar_recents.insert(id.to_owned());
        }
        let mut changes = serde_json::Map::new();
        changes.insert(id.to_owned(), serde_json::Value::Null);
        queue_sidecar_recents_patch(s, changes, true);
    }
    tx.instant();
}

pub(super) fn poll_sidecar_recent_save(s: &mut State) -> bool {
    let finished = s.screen.launcher_mut().and_then(|l| {
        let (target_host, notify_on_error, rx) = l.sidecar_recent_save_job.as_ref()?;
        let outcome = match rx.try_recv() {
            Ok(outcome) => outcome,
            Err(codenomad_client::TryRecvError::Closed) => {
                codenomad_client::settings::PatchOutcome::Uncertain
            }
            Err(codenomad_client::TryRecvError::Empty) => return None,
        };
        let same_host =
            saved_server::host(l).is_some_and(|host| host.client_id == target_host.as_str());
        let notify = *notify_on_error || l.pending_sidecar_recent_notify;
        l.sidecar_recent_save_job = None;
        if !same_host {
            l.local_sidecar_recents.clear();
            l.removed_sidecar_recents.clear();
            l.pending_sidecar_recent_patch.clear();
            l.pending_sidecar_recent_notify = false;
            return Some(None);
        }
        Some(Some((notify, outcome)))
    });
    let Some(result) = finished else {
        return false;
    };
    let Some((notify_on_error, outcome)) = result else {
        return true;
    };
    match outcome {
        codenomad_client::settings::PatchOutcome::Applied(value) => {
            let next_queued = s.screen.launcher_mut().and_then(|l| {
                (!l.pending_sidecar_recent_patch.is_empty()).then(|| {
                    (
                        std::mem::take(&mut l.pending_sidecar_recent_patch),
                        std::mem::take(&mut l.pending_sidecar_recent_notify),
                    )
                })
            });
            if let Some((changes, next_notify)) = next_queued {
                spawn_sidecar_recents_patch(s, changes, next_notify);
            } else {
                if let Some(l) = s.screen.launcher_mut() {
                    l.local_sidecar_recents.clear();
                    l.removed_sidecar_recents.clear();
                }
                crate::settings::apply_sidecar_recents_snapshot(s, &value);
            }
        }
        codenomad_client::settings::PatchOutcome::Rejected
        | codenomad_client::settings::PatchOutcome::Uncertain => {
            if let Some(l) = s.screen.launcher_mut() {
                l.pending_sidecar_recent_patch.clear();
                l.pending_sidecar_recent_notify = false;
                l.local_sidecar_recents.clear();
                l.removed_sidecar_recents.clear();
            }
            crate::settings::invalidate_state_snapshot(s);
            if notify_on_error
                && let Some(host) = s.screen.launcher().and_then(saved_server::host).cloned()
            {
                let loc = crate::settings::app_locale(s);
                crate::strings::with_locale(loc, || {
                    crate::shell::notifications::emit_from(
                        s,
                        host,
                        crate::shell::notifications::Category::Settings,
                        crate::strings::t("settings.preferenceSaveFailed").into(),
                        true,
                    );
                });
            }
        }
    }
    true
}

pub(super) fn poll_recent_save(s: &mut State) -> bool {
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    let mut home = None;
    let (mut changed, mut failed) = super::remote_recents::settle_sidecars(l);
    let wake = l.wake.clone();
    let host = saved_server::host(l).cloned();
    l.recent_writes.retain_mut(|q| {
        let outcome = match q.rx.try_recv() {
            Ok(value) => value,
            Err(codenomad_client::TryRecvError::Empty) => return true,
            Err(codenomad_client::TryRecvError::Closed) => PatchOutcome::Uncertain,
        };
        changed = true;
        // Keep the last confirmed snapshot even if a trailing edit fails.
        if let (Some(saved), PatchOutcome::Applied(value)) = (&q.saved, &outcome)
            && let Some(rows) = value["recentFolders"].as_array()
        {
            saved.lock().unwrap().get_or_insert_default().folders = rows.clone();
            if let Some(history) = l.saved_histories.iter_mut().find(|h| h.matches(&q.backend)) {
                history.written = true;
            }
        }
        if q.rows != q.sent || !q.pending_names.is_empty() {
            // Only the trailing edits are new. The first write may already have committed.
            failed |= !matches!(outcome, PatchOutcome::Applied(_));
            *q = RecentWrite::start(
                q.backend.clone(),
                q.saved.clone(),
                q.sent.clone(),
                q.rows.clone(),
                std::mem::take(&mut q.pending_names),
                wake.clone(),
            );
            return true;
        }
        let value = match outcome {
            PatchOutcome::Applied(v) => Some(v),
            _ => {
                failed = true;
                None
            }
        };
        if l.connection.as_ref().is_some_and(|b| q.matches(b)) {
            l.custom_names.clear();
            l.removed_recents.clear();
        }
        if host.as_ref().is_some_and(|b| q.matches(b)) {
            home = Some(value);
        }
        false
    });
    match home {
        Some(Some(value)) => crate::settings::apply_recent_folders_snapshot(s, &value),
        Some(None) => crate::settings::invalidate_state_snapshot(s),
        None => {}
    }
    if failed {
        let loc = crate::settings::app_locale(s);
        crate::strings::with_locale(loc, || {
            crate::shell::notifications::emit_outcome(
                s,
                crate::shell::notifications::Category::Settings,
                None,
                crate::strings::t("settings.preferenceSaveFailed"),
                true,
            );
        });
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::{MAX_RECENT_FOLDERS, merge_recent_folders_diff};
    use serde_json::json;

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn active_saved_tab_renames_only_existing_rows_without_a_display_snapshot() {
        use crate::{files::test_http::Http, launcher, platform, workspace};
        use codenomad_client::settings::servers::{RemoteServerProfile, admit_profile};

        platform::block_on(async {
            let http = Http::new().await;
            let profile: RemoteServerProfile = serde_json::from_value(json!({
                "id":"studio", "baseUrl":"https://studio.example"
            }))
            .unwrap();
            let host = http.backend.clone();
            let admission = tokio::spawn(async move {
                let headers = format!(
                    "HTTP/1.1 200 OK\r\nX-CodeNomad-Backend-Authority: {}\r\nConnection: close\r\n\r\n",
                    "b".repeat(43)
                );
                http.accept()
                    .await
                    .send(&headers, br#"{"apiContract":1,"serverId":"remote"}"#)
                    .await;
                http
            });
            let backend = admit_profile(&host, &profile).await.unwrap();
            let http = admission.await.unwrap();
            let mut s = crate::init();
            let mut ui = workspace::Ui::new();
            ui.fixture_ready();
            s.workspace = Some(ui);
            let mut l = launcher::Launcher::fixture();
            l.saved_server = Some(launcher::saved_server::Selection::fixture_connected(
                profile,
                backend.clone(),
                "remote".into(),
            ));
            l.connection = Some(backend);
            l.server_id = Some("remote".into());
            let project = crate::catalog::Project {
                id: "p".into(),
                path: "/repo".into(),
                temporary: false,
            };
            l.project = Some(project.clone());
            s.screen = crate::Screen::Launcher(Box::new(l));
            workspace::opened(&mut s, &project);
            let tab = s.workspace.as_ref().unwrap().active_key().to_owned();
            assert!(super::current_recent_rows(&s).is_none());
            super::persist_tab_name(&mut s, &tab, Some("Edited"));
            let read = http.accept().await;
            assert!(
                read.header
                    .starts_with("GET /api/backends/studio/api/storage/state/ui?authoritative=1 ")
            );
            read.reply(
                200,
                json!({"recentFolders":[{"path":"/repo","extra":7},{"path":"/other"}]}),
            )
            .await;
            let patch = http.accept().await;
            assert!(
                patch
                    .header
                    .starts_with("PATCH /api/backends/studio/api/storage/state/ui ")
            );
            assert_eq!(
                patch.body,
                json!({"recentFolders":[{"path":"/repo","extra":7,"projectName":"Edited"},{"path":"/other"}]})
            );
            let saved = patch.body.clone();
            super::persist_tab_name(&mut s, &tab, Some("Later"));
            patch.reply(200, saved).await;
            crate::files::test_http::wait(async {
                while !super::poll_recent_save(&mut s) {
                    tokio::task::yield_now().await;
                }
            })
            .await;
            http.accept()
                .await
                .reply(200, json!({"recentFolders":[{"path":"/other"}]}))
                .await;
            crate::files::test_http::wait(async {
                while !s.screen.launcher().unwrap().recent_writes.is_empty() {
                    super::poll_recent_save(&mut s);
                    tokio::task::yield_now().await;
                }
            })
            .await;
            http.quiet().await;
            assert_eq!(
                super::current_recent_rows(&s).unwrap(),
                vec![json!({"path":"/other"})]
            );
        });
    }

    #[test]
    fn unchanged_windows_duplicates_cannot_undo_a_concurrent_recent_edit() {
        let base = vec![
            json!({"path":r"D:\Repos\Alpha\", "lastAccessed":300,"projectName":"Alpha"}),
            json!({"path":"d:/repos/alpha","lastAccessed":200,"projectName":"Old"}),
        ];
        let next = super::upsert_recent_row(base.clone(), "/other", 400, None);
        for current in [
            vec![],
            vec![json!({"path":"d:/repos/alpha","projectName":"New","lastAccessed":350})],
        ] {
            let expected = super::upsert_recent_row(current.clone(), "/other", 400, None);
            assert_eq!(merge_recent_folders_diff(&base, &next, current), expected);
        }
        let mut renamed = base.clone();
        for row in &mut renamed {
            row["projectName"] = "New".into();
        }
        assert!(merge_recent_folders_diff(&base, &renamed, vec![]).is_empty());
    }

    #[test]
    fn reopening_a_saved_folder_keeps_a_concurrent_rename_and_the_newer_timestamp() {
        let initial = vec![json!({"path": "/srv/a", "lastAccessed": 1})];
        let next = super::upsert_recent_row(initial.clone(), "/srv/a", 5, None);
        assert_eq!(merge_recent_folders_diff(&initial, &next, Vec::new()), next);
        for timestamp in [3, 7] {
            let current =
                vec![json!({"path": "/srv/a", "projectName": "Alpha", "lastAccessed": timestamp})];
            let merged = merge_recent_folders_diff(&initial, &next, current);
            assert_eq!(merged[0]["projectName"], "Alpha");
            assert_eq!(merged[0]["lastAccessed"], timestamp.max(5));
        }
    }

    #[test]
    fn saved_folder_eviction_uses_the_latest_server_access_times() {
        let initial: Vec<_> = (0..MAX_RECENT_FOLDERS)
            .map(|i| json!({"path": format!("/srv/{i}"), "lastAccessed": i}))
            .collect();
        let next = super::upsert_recent_row(initial.clone(), "/srv/new", 500, None);
        let mut current = initial.clone();
        current[0]["lastAccessed"] = 600.into();
        let merged = merge_recent_folders_diff(&initial, &next, current);
        assert_eq!(merged.len(), MAX_RECENT_FOLDERS);
        assert_eq!(merged[0]["path"], "/srv/0");
        assert_eq!(merged[1]["path"], "/srv/new");
        assert!(!merged.iter().any(|row| row["path"] == "/srv/1"));
    }

    #[test]
    fn merge_recent_folders_diff_preserves_concurrent_remote_edits_and_applies_local_changes() {
        let expected = vec![
            json!({"path": "/srv/alpha", "lastAccessed": 100}),
            json!({"path": "/srv/beta", "lastAccessed": 90}),
        ];
        // Local user renamed alpha and removed beta.
        let next =
            vec![json!({"path": "/srv/alpha", "lastAccessed": 100, "projectName": "Alpha Prime"})];
        // Concurrently, another client opened gamma on the same saved server.
        let current = vec![
            json!({"path": "/srv/gamma", "lastAccessed": 200}),
            json!({"path": "/srv/alpha", "lastAccessed": 100}),
            json!({"path": "/srv/beta", "lastAccessed": 90}),
        ];
        let merged = merge_recent_folders_diff(&expected, &next, current);
        assert_eq!(
            merged,
            vec![
                json!({"path": "/srv/gamma", "lastAccessed": 200}),
                json!({"path": "/srv/alpha", "lastAccessed": 100, "projectName": "Alpha Prime"}),
            ]
        );
    }

    #[test]
    fn merge_recent_folders_diff_handles_non_canonical_paths_without_duplication() {
        let expected = vec![
            json!({"path": r"\\?\C:\repo", "lastAccessed": 100}),
            json!({"path": "~/edited", "lastAccessed": 90}),
            json!({"path": "~/removed", "lastAccessed": 80}),
        ];
        let next = vec![
            json!({"path": r"\\?\C:\repo", "lastAccessed": 100}),
            json!({"path": "~/edited", "lastAccessed": 90, "projectName": "Home"}),
        ];
        let current = vec![
            json!({"path": "/srv/concurrent", "lastAccessed": 200}),
            json!({"path": r"\\?\C:\repo", "lastAccessed": 100}),
            json!({"path": "~/edited", "lastAccessed": 90}),
            json!({"path": "~/removed", "lastAccessed": 80}),
        ];
        let merged = merge_recent_folders_diff(&expected, &next, current);
        assert_eq!(
            merged,
            vec![
                json!({"path": "/srv/concurrent", "lastAccessed": 200}),
                json!({"path": r"\\?\C:\repo", "lastAccessed": 100}),
                json!({"path": "~/edited", "lastAccessed": 90, "projectName": "Home"}),
            ]
        );
    }

    #[test]
    fn merge_recent_folders_diff_updates_and_clears_project_name_across_windows_spellings() {
        // Rename applies to every equivalent Windows spelling in current.
        let expected_set = vec![json!({"path": r"C:\Work\Repo", "lastAccessed": 100})];
        let next_set =
            vec![json!({"path": r"C:\Work\Repo", "lastAccessed": 100, "projectName": "Custom"})];
        let current_set = vec![
            json!({"path": r"C:\Work\Repo", "lastAccessed": 100}),
            json!({"path": "c:/work/repo/", "lastAccessed": 95}),
        ];
        let merged_set = merge_recent_folders_diff(&expected_set, &next_set, current_set);
        assert_eq!(
            merged_set,
            vec![
                json!({"path": r"C:\Work\Repo", "lastAccessed": 100, "projectName": "Custom"}),
                json!({"path": "c:/work/repo/", "lastAccessed": 95, "projectName": "Custom"}),
            ]
        );

        // Clearing projectName (Some -> None) clears every equivalent spelling in current.
        let next_clear = vec![json!({"path": r"C:\Work\Repo", "lastAccessed": 100})];
        let merged_clear = merge_recent_folders_diff(&next_set, &next_clear, merged_set);
        assert_eq!(
            merged_clear,
            vec![
                json!({"path": r"C:\Work\Repo", "lastAccessed": 100}),
                json!({"path": "c:/work/repo/", "lastAccessed": 95}),
            ]
        );
    }

    #[test]
    fn merge_recent_folders_diff_preserves_multi_addition_order_and_enforces_cap() {
        let expected = vec![json!({"path": "/srv/existing-0", "lastAccessed": 100})];
        let next = vec![
            json!({"path": "/srv/new-first", "lastAccessed": 500}),
            json!({"path": "/srv/new-second", "lastAccessed": 499}),
            json!({"path": "/srv/new-third", "lastAccessed": 498}),
            json!({"path": "/srv/existing-0", "lastAccessed": 100}),
        ];
        let current: Vec<serde_json::Value> = (0..MAX_RECENT_FOLDERS)
            .map(|i| json!({"path": format!("/srv/existing-{i}"), "lastAccessed": 100 + i as u64}))
            .collect();
        let merged = merge_recent_folders_diff(&expected, &next, current);
        assert_eq!(merged.len(), MAX_RECENT_FOLDERS);
        assert_eq!(merged[0]["path"], "/srv/new-first");
        assert_eq!(merged[1]["path"], "/srv/new-second");
        assert_eq!(merged[2]["path"], "/srv/new-third");
        assert_eq!(
            merged[3]["path"],
            format!("/srv/existing-{}", MAX_RECENT_FOLDERS - 1)
        );
        assert_eq!(merged[MAX_RECENT_FOLDERS - 1]["path"], "/srv/existing-3");
    }

    #[test]
    fn merge_recent_folders_diff_merges_concurrent_same_path_additions() {
        let expected = vec![];
        let next = vec![
            json!({"path": "/srv/shared", "lastAccessed": 300, "projectName": "Local Name"}),
            json!({"path": "/srv/remote-newer", "lastAccessed": 150}),
        ];
        let current = vec![
            json!({"path": "/srv/shared", "lastAccessed": 200}),
            json!({"path": "/srv/remote-newer", "lastAccessed": 250, "projectName": "Remote Name"}),
        ];
        let merged = merge_recent_folders_diff(&expected, &next, current);
        assert_eq!(
            merged,
            vec![
                json!({"path": "/srv/shared", "lastAccessed": 300, "projectName": "Local Name"}),
                json!({"path": "/srv/remote-newer", "lastAccessed": 250, "projectName": "Remote Name"}),
            ]
        );
    }
}
