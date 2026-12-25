#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod view;

use crate::{
    State,
    launcher::recent,
    settings,
    shell::{Panels, blocked_by_higher_modal, directory_browser, shortcuts, temporary},
    workspace,
};
use rune::{Key, KeyEvent, Mods, Tx, edit::TextEdit};
use std::{collections::HashSet, rc::Rc};

pub(crate) use view::append_overlay;

pub(super) const DIALOG_KEY: &str = "new-instance-launcher";
pub(super) const SCRIM_KEY: &str = "new-instance-launcher-scrim";
pub(super) const SEARCH_FIELD: &str = "new-instance-launcher-search";
pub(super) const LIST_KEY: &str = "new-instance-launcher-list";
pub(super) const TEMPORARY_BUTTON: &str = "new-instance-launcher-temporary";
pub(crate) const NEW_TAB_KEY: &str = "project-tabs-new";
const OPEN_BADGE_PREFIX: &str = "new-instance-launcher-open-";

pub(super) fn item_key(index: usize) -> String {
    format!("new-instance-launcher-item-{index}")
}

pub(super) fn open_badge_key(index: usize) -> String {
    format!("{OPEN_BADGE_PREFIX}{index}")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RecentKind {
    Device(crate::launcher::device_tabs::Target),
    Local,
    SideCar,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RecentEntry {
    pub(super) kind: RecentKind,
    pub(super) key: String,
    pub(super) label: String,
    pub(super) path: String,
    pub(super) display_path: String,
    pub(super) open_tab_index: Option<usize>,
    pub(super) open_elsewhere: bool,
    pub(super) last_accessed: Option<u64>,
}

#[derive(Default)]
pub(crate) struct LauncherMenu {
    open: bool,
    scope: Option<Rc<()>>,
    connection_generation: Option<u64>,
    query: TextEdit,
    selected_key: Option<String>,
    ignore_pointer_hover: bool,
    last_pointer_pos: Option<(f32, f32)>,
    return_focus: Option<String>,
    pending_restore_focus: Option<String>,
    viewport: (f32, f32),
}

impl LauncherMenu {
    pub(crate) fn is_open(&self, scope: &Rc<()>) -> bool {
        self.open
            && self
                .scope
                .as_ref()
                .is_some_and(|owner| Rc::ptr_eq(owner, scope))
    }

    pub(crate) fn dismiss(&mut self) {
        self.open = false;
        self.scope = None;
        self.connection_generation = None;
        self.query = TextEdit::new("");
        self.selected_key = None;
        self.ignore_pointer_hover = false;
        self.last_pointer_pos = None;
        self.return_focus = None;
        self.pending_restore_focus = None;
    }
}

fn blocked_for_open(s: &State) -> bool {
    blocked_by_higher_modal(s) || shortcuts::modal_open(s)
}

pub(crate) fn is_open(s: &State) -> bool {
    s.shell.new_instance_launcher.is_open(&s.input_scope)
}

pub(crate) fn is_composing(s: &State) -> bool {
    is_open(s) && s.shell.new_instance_launcher.query.is_composing()
}

pub(crate) fn measure(s: &mut State, [_, _, width, height]: [f32; 4], tx: &mut Tx) -> bool {
    let viewport = &mut s.shell.new_instance_launcher.viewport;
    if *viewport != (width, height) {
        *viewport = (width, height);
        if is_open(s) {
            tx.instant();
        }
        true
    } else {
        false
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    if let Some(target) = s.shell.new_instance_launcher.pending_restore_focus.take() {
        if !is_open(s) && tx.focused().is_none() {
            tx.return_focus(target, tx.focus_visible());
        }
        changed = true;
    }
    if !is_open(s) {
        if s.shell.new_instance_launcher.open {
            s.shell.new_instance_launcher.dismiss();
            return true;
        }
        return changed;
    }
    let current_conn_gen = s.screen.launcher().map(|l| l.connection_generation());
    if blocked_by_higher_modal(s)
        || current_conn_gen != s.shell.new_instance_launcher.connection_generation
    {
        s.shell.new_instance_launcher.dismiss();
        tx.instant();
        return true;
    }
    if settings::can_pick_sidecar(s) {
        changed |= settings::ensure_sidecars_loaded(s);
    }
    changed
}

#[cfg(test)]
pub(crate) fn open(s: &mut State, tx: &mut Tx) -> bool {
    open_with_return_focus(s, None, tx)
}

pub(crate) fn open_with_return_focus(
    s: &mut State,
    explicit_return: Option<String>,
    tx: &mut Tx,
) -> bool {
    if is_open(s) || blocked_for_open(s) || s.workspace.is_none() {
        return false;
    }
    let return_focus = explicit_return.or_else(|| {
        tx.focused()
            .filter(|key| !key.starts_with("command-palette-"))
            .map(str::to_owned)
            .or_else(|| Some(NEW_TAB_KEY.to_owned()))
    });
    Panels::dismiss_outside(s, tx);
    if settings::can_pick_sidecar(s) {
        settings::ensure_sidecars_loaded(s);
    }
    let scope = s.input_scope.clone();
    let connection_generation = s.screen.launcher().map(|l| l.connection_generation());
    let menu = &mut s.shell.new_instance_launcher;
    menu.dismiss();
    menu.open = true;
    menu.scope = Some(scope);
    menu.connection_generation = connection_generation;
    menu.query = TextEdit::new("");
    menu.query.focused = true;
    menu.ignore_pointer_hover = true;
    menu.return_focus = return_focus;
    tx.scroll_to_instant(LIST_KEY, 0.0, 0.0);
    tx.focus_when_shown(SEARCH_FIELD, true);
    tx.instant();
    true
}

pub(crate) fn close(s: &mut State, tx: &mut Tx) {
    if !is_open(s) {
        return;
    }
    let target = s.shell.new_instance_launcher.return_focus.take();
    s.shell.new_instance_launcher.dismiss();
    if let Some(target) = target {
        tx.return_focus(target, tx.focus_visible());
    }
    tx.instant();
}

pub(super) fn dismiss_outside(s: &mut State, tx: &mut Tx) {
    if !is_open(s) {
        return;
    }
    s.shell.new_instance_launcher.dismiss();
    tx.instant();
}

pub(crate) fn open_from_strip(s: &mut State, tx: &mut Tx) {
    open_with_return_focus(s, Some(NEW_TAB_KEY.to_owned()), tx);
}

/// This computer's SideCars belong to its own tabs; a saved server's are listed through it.
fn offers_host_sidecars(s: &State) -> bool {
    s.screen.launcher().is_none_or(|l| l.saved_server.is_none()) && settings::can_pick_sidecar(s)
}

pub(super) fn all_entries(s: &State) -> Vec<RecentEntry> {
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    let launcher = s.screen.launcher();
    // A saved server's tab lists that server's projects; this computer's are on the New tab page.
    let remote = launcher.and_then(|l| l.saved_server.as_ref());
    let host_server = launcher.and_then(crate::launcher::saved_server::host_server_id);
    let recent_rows = if remote.is_some() {
        settings::decode_recent_folders(crate::launcher::current_recent_rows(s).unwrap_or_default())
    } else if launcher.is_some_and(crate::launcher::device_tabs::paired) {
        Vec::new()
    } else {
        crate::settings::recent_folders(s)
    };
    let open: Vec<(usize, String, Option<String>)> = match &s.workspace {
        Some(ui) if remote.is_some() => workspace::workspace_recent_folders(s)
            .into_iter()
            .filter(|(_, _, temporary, _)| !temporary)
            .filter_map(|(folder, name, _, tab)| Some((ui.device_tab_index(&tab?)?, folder, name)))
            .collect(),
        Some(ui) => ui
            .open_recent_workspaces()
            .filter(|(_, w)| w.matches_primary_host(host_server))
            .map(|(index, w)| (index, w.folder.clone(), w.project_name.clone()))
            .collect(),
        None => Vec::new(),
    };
    for (index, folder, project_name) in open {
        if !folder.trim().is_empty()
            && seen.insert(directory_browser::normalize_folder_key(&folder))
        {
            let label = project_name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| codenomad_client::server_path_basename(&folder))
                .to_owned();
            let last_accessed = recent_rows
                .iter()
                .find(|(recent, _, _)| codenomad_client::same_server_path(recent, &folder))
                .and_then(|(_, ts, _)| *ts);
            entries.push(RecentEntry {
                kind: RecentKind::Local,
                key: format!("local:{folder}"),
                label,
                display_path: recent::display_path(&folder),
                path: folder,
                open_tab_index: Some(index),
                open_elsewhere: false,
                last_accessed,
            });
        }
    }
    let local_launcher = launcher.filter(|l| l.saved_server.is_none());
    let projects = launcher.map_or(&[][..], |l| l.projects.as_slice());
    for (folder, last_accessed, saved_name) in recent_rows {
        if folder.trim().is_empty() {
            continue;
        }
        if local_launcher.is_some_and(|l| {
            l.removed_recents
                .iter()
                .any(|removed| codenomad_client::same_server_path(removed, &folder))
        }) {
            continue;
        }
        let key = directory_browser::normalize_folder_key(&folder);
        if crate::workspace::temporary_recent_folder(s, &folder) {
            continue;
        }
        if seen.insert(key) {
            let custom_name = local_launcher.and_then(|l| {
                l.custom_names
                    .iter()
                    .find(|(p, _)| codenomad_client::same_server_path(p, &folder))
                    .map(|(_, name)| name.as_str())
            });
            let label = custom_name
                .or(saved_name.as_deref())
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| codenomad_client::server_path_basename(&folder))
                .to_owned();
            let open_elsewhere = projects
                .iter()
                .any(|project| codenomad_client::same_server_path(&project.path, &folder));
            entries.push(RecentEntry {
                kind: RecentKind::Local,
                key: format!("local:{folder}"),
                label,
                display_path: recent::display_path(&folder),
                path: folder,
                open_tab_index: None,
                open_elsewhere,
                last_accessed,
            });
        }
    }
    if let Some(l) = launcher {
        let mut rows = Vec::new();
        crate::launcher::device_tabs::append(s, l, &mut rows, None);
        if let (Some(selected), Some(server), Some(backend)) = (
            &l.saved_server,
            l.server_id.as_deref(),
            crate::launcher::remote_sidecars::browsed_server(l),
        ) {
            let profile = &selected.profile;
            let source = codenomad_client::settings::servers::display_name(
                profile,
                &settings::remote_servers_snapshot(s),
            );
            for item in crate::launcher::remote_sidecars::display_items(l)
                .filter(|item| item.status.is_running())
            {
                let key = crate::launcher::device_tabs::key(&profile.id, server, &item.id, true);
                let open = workspace::open_tab_for_remote_sidecar(s, backend, &item.id);
                entries.push(RecentEntry {
                    key: format!("device:{key}"),
                    kind: RecentKind::Device(crate::launcher::device_tabs::Target {
                        key,
                        profile: profile.id.clone(),
                        server: server.into(),
                        path: item.id.clone(),
                        sidecar: true,
                        source: source.clone(),
                    }),
                    label: item.name.clone(),
                    path: item.id.clone(),
                    display_path: format!(
                        "{} · {}",
                        source,
                        crate::strings::t("folderSelection.recent.sidecar")
                    ),
                    open_tab_index: open
                        .and_then(|key| s.workspace.as_ref()?.device_tab_index(&key)),
                    open_elsewhere: false,
                    last_accessed: None,
                });
            }
        }
        for row in rows {
            let recent::RecentKind::Device(target) = row.kind else {
                continue;
            };
            // A saved server's tab keeps only what this computer opened on that server.
            if remote.is_some_and(|p| p.profile.id != target.profile) {
                continue;
            }
            if (target.profile.is_empty() || remote.is_some())
                && !target.sidecar
                && !seen.insert(directory_browser::normalize_folder_key(&row.path))
            {
                continue;
            }
            if target.profile.is_empty() && target.sidecar {
                continue;
            }
            if target.sidecar
                && l.saved_server
                    .as_ref()
                    .is_some_and(|p| p.profile.id == target.profile)
            {
                continue;
            }
            // On the tab's own server the folder opens through its connection.
            let (key, display_path, kind) = if remote.is_some() {
                (
                    format!("local:{}", row.path),
                    row.display_path,
                    RecentKind::Local,
                )
            } else {
                (
                    format!("device:{}", target.key),
                    format!("{} · {}", target.source, row.display_path),
                    RecentKind::Device(target),
                )
            };
            entries.push(RecentEntry {
                key,
                display_path,
                kind,
                path: row.path,
                label: row.display_name,
                open_tab_index: row
                    .open_tab_key
                    .and_then(|key| s.workspace.as_ref()?.device_tab_index(&key)),
                open_elsewhere: false,
                last_accessed: row.last_accessed,
            });
        }
    }
    if offers_host_sidecars(s) {
        let open_sidecars: Vec<(usize, &str)> = s
            .workspace
            .as_ref()
            .map(|ui| ui.open_host_sidecars().collect())
            .unwrap_or_default();
        for sidecar in settings::sidecars_snapshot(s) {
            if !sidecar.status.is_running() {
                continue;
            }
            let open_tab_index = open_sidecars
                .iter()
                .find(|(_, id)| *id == sidecar.id.as_str())
                .map(|(index, _)| *index);
            entries.push(RecentEntry {
                kind: RecentKind::SideCar,
                key: format!("sidecar:{}", sidecar.id),
                label: sidecar.name,
                path: sidecar.id,
                display_path: String::new(),
                open_tab_index,
                open_elsewhere: false,
                last_accessed: None,
            });
        }
    }
    entries
}

pub(super) fn filtered_entries(s: &State) -> (Vec<RecentEntry>, bool) {
    let all = all_entries(s);
    let has_any = !all.is_empty();
    let query = &s.shell.new_instance_launcher.query.text;
    let filtered = all
        .into_iter()
        .filter(|entry| {
            recent::matches_query(query, &[&entry.label, &entry.path, &entry.display_path])
        })
        .collect();
    (filtered, has_any)
}

pub(super) fn explicit_selection(
    entries: &[RecentEntry],
    selected_key: Option<&str>,
) -> Option<usize> {
    selected_key.and_then(|key| entries.iter().position(|entry| entry.key == key))
}

pub(super) fn resolved_selection(
    entries: &[RecentEntry],
    selected_key: Option<&str>,
) -> Option<usize> {
    if entries.is_empty() {
        return None;
    }
    explicit_selection(entries, selected_key).or(Some(0))
}

pub(super) fn select_entry(s: &mut State, entry_key: &str, tx: &mut Tx) {
    let (entries, _) = filtered_entries(s);
    let Some(entry) = entries.into_iter().find(|entry| entry.key == entry_key) else {
        return;
    };
    let return_focus = s.shell.new_instance_launcher.return_focus.take();
    s.shell.new_instance_launcher.dismiss();
    match entry.kind {
        RecentKind::Device(target) if !target.profile.is_empty() => {
            crate::launcher::remote_sidecars::open_device(s, target, tx);
        }
        RecentKind::Local | RecentKind::Device(_) => {
            if !directory_browser::open_workspace_folder(s, &entry.path, tx)
                && let Some(target) = return_focus
            {
                tx.return_focus(target, tx.focus_visible());
            }
        }
        RecentKind::SideCar => {
            if offers_host_sidecars(s) && workspace::can_new(s) {
                workspace::open_sidecar_tab(s, &entry.path, tx);
            } else if let Some(target) = return_focus {
                tx.return_focus(target, tx.focus_visible());
            }
        }
    }
    tx.instant();
}

pub(super) fn join_open_tab(s: &mut State, index: usize, tx: &mut Tx) {
    s.shell.new_instance_launcher.dismiss();
    workspace::select_index(s, index, tx);
    tx.instant();
}

pub(super) fn open_temporary(s: &mut State, tx: &mut Tx) {
    if !is_open(s) || !temporary::can_create(s) {
        return;
    }
    let return_focus = s.shell.new_instance_launcher.return_focus.take();
    s.shell.new_instance_launcher.dismiss();
    if !temporary::create(s, tx)
        && let Some(target) = return_focus
    {
        tx.return_focus(target, tx.focus_visible());
    }
    tx.instant();
}

fn move_selection(s: &mut State, delta: isize, tx: &mut Tx) {
    let (entries, _) = filtered_entries(s);
    if entries.is_empty() {
        s.shell.new_instance_launcher.selected_key = None;
        return;
    }
    let next = match explicit_selection(
        &entries,
        s.shell.new_instance_launcher.selected_key.as_deref(),
    ) {
        Some(current) => (current as isize + delta).rem_euclid(entries.len() as isize) as usize,
        None if delta >= 0 => 0,
        None => entries.len() - 1,
    };
    s.shell.new_instance_launcher.selected_key = Some(entries[next].key.clone());
    s.shell.new_instance_launcher.ignore_pointer_hover = true;
    tx.scroll_into_view_in(LIST_KEY, item_key(next));
}

fn select_edge(s: &mut State, last: bool, tx: &mut Tx) {
    let (entries, _) = filtered_entries(s);
    if entries.is_empty() {
        return;
    }
    let next = if last { entries.len() - 1 } else { 0 };
    s.shell.new_instance_launcher.selected_key = Some(entries[next].key.clone());
    s.shell.new_instance_launcher.ignore_pointer_hover = true;
    tx.scroll_into_view_in(LIST_KEY, item_key(next));
}

pub(crate) fn handle_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !is_open(s) {
        if !blocked_for_open(s)
            && s.workspace.is_some()
            && tx.focused() == Some(NEW_TAB_KEY)
            && event.key == Key::Down
            && (event.mods == Mods::default()
                || event.mods
                    == (Mods {
                        alt: true,
                        ..Mods::default()
                    }))
        {
            if !tx.key_repeat() {
                open_from_strip(s, tx);
            }
            return true;
        }
        return false;
    }
    if is_composing(s) || blocked_by_higher_modal(s) {
        return false;
    }
    if event.key == Key::Escape && event.mods == Mods::default() {
        if !tx.key_repeat() {
            close(s, tx);
        }
        return true;
    }
    if event.mods != Mods::default() {
        return false;
    }
    match event.key {
        Key::Down => {
            move_selection(s, 1, tx);
            true
        }
        Key::Up => {
            move_selection(s, -1, tx);
            true
        }
        Key::Home if !tx.focus_within(SEARCH_FIELD) => {
            select_edge(s, false, tx);
            true
        }
        Key::End if !tx.focus_within(SEARCH_FIELD) => {
            select_edge(s, true, tx);
            true
        }
        Key::Enter
            if !tx.focused().is_some_and(|focused| {
                focused == TEMPORARY_BUTTON || focused.starts_with(OPEN_BADGE_PREFIX)
            }) =>
        {
            if !tx.key_repeat() {
                let (entries, _) = filtered_entries(s);
                if let Some(index) = resolved_selection(
                    &entries,
                    s.shell.new_instance_launcher.selected_key.as_deref(),
                ) {
                    let key = entries[index].key.clone();
                    select_entry(s, &key, tx);
                }
            }
            true
        }
        _ => false,
    }
}

#[cfg(test)]
pub(super) fn set_query_for_test(s: &mut State, text: &str) {
    s.shell.new_instance_launcher.query.replace_text(text);
    s.shell.new_instance_launcher.selected_key = None;
}
