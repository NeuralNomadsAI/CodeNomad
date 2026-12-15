use super::{
    Cache, State, Tab, TextEdit, Tx, Ui, Workspace, busy, capture, capture_files_mode, entry,
    same_project,
};
use crate::{launcher::remote_sidecars::same_remote_server, platform};

pub(super) fn stash(s: &mut State) {
    // History browsing is temporary; inactive tabs retain only their fresh draft.
    crate::composer::cancel_auto_session(s);
    crate::composer::recall::restore(s);
    s.composer.on_tab_stash();
    capture_files_mode(s);
    capture(s);
    s.attachments.cancel();
    s.composer.picker.reset();
    s.composer.device.cancel();
    crate::chat::suspend(s);
    if let Some(files) = &mut s.files {
        files.activate(false);
    }
    if let Some(git) = &mut s.git.owner {
        git.activate(false);
    }
    s.status_permissions.show(false);
    s.status_services.show(false);
    s.status_services.close_customization();
    s.status_usage.suspend();
    s.loading_from_connected_workspace = false;
    let cache = Cache::take(s);
    if let Some(ui) = &mut s.workspace {
        let stamp = ui
            .entries
            .iter()
            .map(|entry| entry.history_touched)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let entry = &mut ui.entries[ui.active];
        entry.history_touched = stamp;
        entry.catalogue.pause(ui.clock);
        entry.cache = Some(cache);
        entry.wanted_panels = s.shell.wanted;
        if let Some(l) = s.screen.launcher_mut() {
            entry.selected_server = crate::launcher::saved_server::capture(l);
            entry.project = l.project.clone();
            let had_rows = !l.sessions.is_empty() || !l.linked.rows.is_empty();
            entry.sessions = std::mem::take(&mut l.sessions);
            entry.listed_sessions = std::mem::take(&mut l.listed_sessions);
            entry.creation_uncertain = l.creation_uncertain;
            entry.creation_uncertain_linked = l.creation_uncertain_linked.take();
            entry.rebind_after_send = l.rebind_after_send.take();
            l.adopt_recovered_for = None;
            entry.next = l.next.take();
            entry.linked = std::mem::take(&mut l.linked);
            if had_rows {
                l.bump_sessions_revision();
            }
            entry.consumed_cursors = std::mem::take(&mut l.consumed_cursors);
            entry.visits = std::mem::take(&mut l.visits);
            entry.sidebar_edits = Some((
                std::mem::replace(&mut l.title, TextEdit::new("")),
                l.show_title,
                std::mem::replace(&mut l.search, TextEdit::new("")),
                l.show_search,
            ));
        }
    }
}
pub(super) fn activate(s: &mut State, tx: &mut Tx) {
    let active_is_sidecar = s
        .workspace
        .as_ref()
        .is_some_and(|ui| matches!(ui.entries[ui.active].saved, Tab::SideCar(_)));
    let sidecar_changed = s.workspace.as_ref().is_some_and(|ui| {
        let entry = &ui.entries[ui.active];
        let next = matches!(entry.saved, Tab::SideCar(_)).then_some(&entry.key);
        ui.sidecar_activation.as_ref().map(|(key, _)| key) != next
    });
    if (sidecar_changed || !active_is_sidecar) && crate::preview::has_sidecar_preview(s) {
        crate::preview::close_sidecar_preview(s, tx);
    }
    s.shell.leave_project();
    let Some(ui) = &mut s.workspace else {
        return;
    };
    ui.selection_clock += 1;
    let item = &mut ui.entries[ui.active];
    item.last_selected = ui.selection_clock;
    if let Some(in_flight) = item.background_restore.take() {
        ui.openings.revoke_intent(in_flight.intent());
    }
    if sidecar_changed {
        ui.sidecar_activation = match &item.saved {
            Tab::SideCar(_) => Some((item.key.clone(), false)),
            _ => None,
        };
    }
    s.shell.wanted = item.wanted_panels;
    let mut server_switched = false;
    if let Some(l) = s.screen.launcher_mut() {
        server_switched = crate::launcher::saved_server::activate(l, item.selected_server.clone());
        let restored_project = (!item.background_only)
            .then(|| item.project.clone())
            .flatten();
        crate::launcher::set_project(l, restored_project);
        l.sessions = std::mem::take(&mut item.sessions);
        l.listed_sessions = std::mem::take(&mut item.listed_sessions);
        l.next = item.next.take();
        l.linked = std::mem::take(&mut item.linked);
        l.bump_sessions_revision();
        l.consumed_cursors = std::mem::take(&mut item.consumed_cursors);
        l.visits = std::mem::take(&mut item.visits);
        l.folder = TextEdit::new(match &item.saved {
            Tab::Workspace(w) => w.folder.as_str(),
            _ => "",
        });
        l.creation_uncertain = std::mem::take(&mut item.creation_uncertain);
        l.creation_uncertain_linked = std::mem::take(&mut item.creation_uncertain_linked);
        l.rebind_after_send = item.rebind_after_send.take();
        l.error = l.creation_uncertain.then_some("rune.create_error");
        (l.title, l.show_title, l.search, l.show_search) = item
            .sidebar_edits
            .take()
            .unwrap_or_else(|| (TextEdit::new(""), false, TextEdit::new(""), false));
    }
    if server_switched {
        s.session_snapshots.clear();
    }
    let cached_lock = match &ui.entries[ui.active].saved {
        Tab::Workspace(saved) => saved.active_session_id.as_deref().and_then(|session_id| {
            ui.closed_unconfirmed_id(saved, session_id)
                .map(str::to_owned)
        }),
        Tab::Blank | Tab::SideCar(_) => None,
    };
    #[cfg(not(target_arch = "wasm32"))]
    let startup_mutating = ui.persistence.mutating;
    let item = &mut ui.entries[ui.active];
    if let Some(cache) = item.cache.take() {
        #[cfg(not(target_arch = "wasm32"))]
        let mut cache = cache;
        #[cfg(not(target_arch = "wasm32"))]
        if startup_mutating {
            cache.forget_transcript_cache();
        }
        cache.apply(s);
        s.panel_scripts.revalidate();
        if let Some(attempt_id) = cached_lock
            && s.composer.unconfirmed_state().is_none()
        {
            s.composer
                .restore_unconfirmed(crate::composer::UnconfirmedPrompt::locked(attempt_id));
        }
        if s.screen.is_launcher() {
            s.tool_diff_preferences.reset_history_size();
        }
        s.renew_scope();
        if s.screen
            .launcher()
            .is_some_and(|l| l.authentication_required)
        {
            s.show_launcher();
        } else if s
            .screen
            .launcher()
            .is_some_and(|l| l.rebind_after_send.is_some())
            && crate::launcher::session_loaded(s)
        {
            s.show_chat();
        }
        if super::active_session(s).is_none()
            && s.screen
                .launcher()
                .and_then(|l| l.connection.as_ref())
                .is_some_and(|backend| {
                    s.files
                        .as_ref()
                        .is_some_and(|files| !files.uses_connection(backend))
                })
        {
            crate::git::project_opened(s);
        }
        if let Some(files) = &mut s.files {
            files.activate(true);
        }
        if let Some(git) = &mut s.git.owner {
            git.activate(true);
        }
    } else {
        let restore = match &item.saved {
            Tab::Workspace(w) => Some(w.clone()),
            _ => None,
        };
        let reuse_project = item
            .background_only
            .then(|| {
                let project = item.project.clone()?;
                let binding = item.binding.as_ref()?;
                let same_conn = s
                    .screen
                    .launcher()
                    .and_then(|l| l.connection.as_ref())
                    .is_some_and(|conn| binding.client.same_connection(&conn.client));
                same_conn.then_some(project)
            })
            .flatten();
        s.show_launcher();
        if let Some(saved) = restore {
            if let Some(project) = reuse_project {
                crate::launcher::restore_opened(s, project, saved);
            } else {
                crate::launcher::restore(s, saved);
            }
        }
    }
    crate::settings::tab_activated(s);
    crate::chat::resume(s, tx);
    tx.instant();
}

pub(crate) fn sidecar_tab_active(s: &State) -> bool {
    s.workspace
        .as_ref()
        .is_some_and(|ui| ui.sidecar_activation.is_some())
}

pub(crate) fn allows_active_sidecar(s: &State) -> bool {
    s.workspace
        .as_ref()
        .is_none_or(|ui| matches!(ui.entries[ui.active].saved, Tab::SideCar(_)))
}

pub(crate) fn active_sidecar_tab_key(s: &State) -> Option<String> {
    let ui = s.workspace.as_ref()?;
    let entry = ui.entries.get(ui.active)?;
    matches!(entry.saved, Tab::SideCar(_)).then(|| entry.key.clone())
}

/// Close confirmed removals when the window is free. Remote tabs carry their own receipt;
/// only host tabs can be pruned against the host's catalogue.
pub(crate) fn close_unlisted_sidecar_tabs(s: &mut State, tx: &mut Tx) -> bool {
    let Some(ui) = s.workspace.as_ref().filter(|_| !busy(s)) else {
        return false;
    };
    let has_host_tab = ui
        .entries
        .iter()
        .any(|entry| matches!(entry.saved, Tab::SideCar(_)) && entry.remote_sidecar.is_none());
    let listed = if has_host_tab {
        crate::settings::listed_sidecar_ids(s)
    } else {
        None
    };
    if has_host_tab && listed.is_none() {
        crate::settings::reread_stale_sidecars(s);
    }
    let keys: Vec<_> = ui
        .entries
        .iter()
        .filter_map(|entry| {
            let Tab::SideCar(id) = &entry.saved else {
                return None;
            };
            let removed = match &entry.remote_sidecar {
                Some((item, _)) => entry.remote_sidecar_removed && item.id == *id,
                None => listed.as_ref().is_some_and(|items| !items.contains(id)),
            };
            removed.then(|| entry.key.clone())
        })
        .collect();
    if keys.is_empty() {
        return false;
    }
    let tabs = |s: &State| {
        s.workspace.as_ref().map_or(0, |ui| {
            ui.entries
                .iter()
                .filter(|entry| matches!(entry.saved, Tab::SideCar(_)))
                .count()
        })
    };
    let before = tabs(s);
    for key in keys {
        close_ordinary(s, &key, tx);
    }
    tabs(s) != before
}

pub(super) fn poll_sidecar_activation(s: &mut State, tx: &mut Tx) -> bool {
    let Some((id, remote)) = s.workspace.as_ref().and_then(|ui| {
        let (key, opened) = ui.sidecar_activation.as_ref()?;
        let entry = &ui.entries[ui.active];
        match &entry.saved {
            Tab::SideCar(id) if !opened && key == &entry.key && !entry.remote_sidecar_removed => {
                Some((id.clone(), entry.remote_sidecar.clone()))
            }
            _ => None,
        }
    }) else {
        return false;
    };
    let mark_opened = |s: &mut State| {
        if let Some((_, opened)) = s
            .workspace
            .as_mut()
            .and_then(|ui| ui.sidecar_activation.as_mut())
        {
            *opened = true;
        }
    };
    if let Some((sidecar, backend)) = remote {
        mark_opened(s);
        crate::preview::open_sidecar_with_backend(s, sidecar, backend, tx);
        return true;
    }
    if !crate::settings::can_pick_sidecar(s) {
        return false;
    }
    crate::settings::ensure_sidecars_loaded(s);
    let Some(sidecar) = crate::settings::sidecars_snapshot(s)
        .into_iter()
        .find(|sidecar| sidecar.id == id && sidecar.status.is_running())
    else {
        return false;
    };
    mark_opened(s);
    crate::preview::open_sidecar(s, sidecar, tx);
    true
}
pub fn select(s: &mut State, id: &str, tx: &mut Tx) {
    let allowed = s.workspace.as_ref().is_some_and(|ui| {
        ui.entries
            .iter()
            .position(|e| e.key == id)
            .is_some_and(|index| ui.active == index || !busy(s))
    });
    if allowed {
        s.notifications.supersede_navigation();
    }
    select_destination(s, id, tx);
}

pub fn select_relative(s: &mut State, next: bool, tx: &mut Tx) {
    let Some(key) = s.workspace.as_ref().and_then(|ui| {
        let len = ui.entries.len();
        if len <= 1 {
            return None;
        }
        let target = if next {
            (ui.active + 1) % len
        } else if ui.active == 0 {
            len - 1
        } else {
            ui.active - 1
        };
        ui.entries.get(target).map(|entry| entry.key.clone())
    }) else {
        return;
    };
    select(s, &key, tx);
    if s.workspace
        .as_ref()
        .is_some_and(|ui| ui.entries.get(ui.active).is_some_and(|e| e.key == key))
    {
        tx.scroll_into_view_in("project-tabs-scroll", format!("t-{key}"));
    }
}

pub fn select_index(s: &mut State, index: usize, tx: &mut Tx) {
    let Some(key) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.get(index))
        .map(|entry| entry.key.clone())
    else {
        return;
    };
    select(s, &key, tx);
    if s.workspace
        .as_ref()
        .is_some_and(|ui| ui.entries.get(ui.active).is_some_and(|e| e.key == key))
    {
        tx.scroll_into_view_in("project-tabs-scroll", format!("t-{key}"));
    }
}

pub(super) fn select_destination(s: &mut State, id: &str, tx: &mut Tx) {
    let Some(index) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.iter().position(|e| e.key == id))
    else {
        return;
    };
    if s.workspace.as_ref().is_some_and(|ui| ui.active == index) {
        crate::shell::Panels::dismiss_outside(s, tx);
        if crate::preview::is_active_sidecar(s) {
            crate::preview::refresh_remote_sidecar(s, tx);
        } else if let Some((_, opened)) = s
            .workspace
            .as_mut()
            .and_then(|ui| ui.sidecar_activation.as_mut())
        {
            *opened = false;
            poll_sidecar_activation(s, tx);
        }
        return;
    }
    if busy(s) {
        return;
    }
    stash(s);
    let active_key = if let Some(ui) = &mut s.workspace {
        ui.active = index;
        ui.changed();
        ui.entries.get(ui.active).map(|e| e.key.clone())
    } else {
        None
    };
    activate(s, tx);
    poll_sidecar_activation(s, tx);
    if let Some(key) = active_key {
        tx.scroll_into_view_in(
            rune_theme_codenomad::tabs::scroll::SCROLL_KEY,
            format!("t-{key}"),
        );
    }
    super::history_budget::enforce(s);
    capture(s);
}
pub fn can_new(s: &State) -> bool {
    !busy(s)
        && s.workspace
            .as_ref()
            .is_some_and(|ui| ui.entries.len() < super::super::MAX_TABS)
}
pub fn new_tab(s: &mut State, tx: &mut Tx) {
    append_tab(s, Tab::Blank, tx);
}

pub(crate) fn open_sidecar_tab(s: &mut State, id: &str, tx: &mut Tx) {
    if !can_new(s) {
        return;
    }
    append_tab(s, Tab::SideCar(id.to_owned()), tx);
    crate::launcher::remember_sidecar_recent(s, id, crate::launcher::recent::now_epoch_ms());
    poll_sidecar_activation(s, tx);
}

/// Opens a saved server's SideCar in a tab bound to that server's connection.
pub(crate) fn open_remote_sidecar_in_tab(
    s: &mut State,
    sidecar: codenomad_client::sidecars::SideCar,
    backend: crate::backend::Backend,
    tx: &mut Tx,
) -> bool {
    let bound = (sidecar.clone(), backend.clone());
    let set = |s: &mut State| {
        if let Some(ui) = &mut s.workspace {
            let active = ui.active;
            ui.entries[active].remote_sidecar = Some(bound.clone());
            ui.entries[active].remote_sidecar_removed = false;
            // A new revision so the snapshot saved next replaces the one taken as a host SideCar.
            ui.changed();
        }
    };
    if !open_sidecar_tab_entry(s, sidecar, Some(backend), Some(&set), tx) {
        return false;
    }
    crate::launcher::remote_sidecars::remember(s, bound.1, &bound.0.id);
    true
}

pub(crate) fn open_sidecar_in_tab(
    s: &mut State,
    sidecar: codenomad_client::sidecars::SideCar,
    backend: Option<crate::backend::Backend>,
    tx: &mut Tx,
) -> bool {
    if let Some(key) = open_tab_for_host_sidecar(s, &sidecar.id) {
        select(s, &key, tx);
        if active_sidecar_tab_key(s).as_ref() != Some(&key) {
            return false;
        }
        crate::launcher::remember_sidecar_recent(
            s,
            &sidecar.id,
            crate::launcher::recent::now_epoch_ms(),
        );
        return true;
    }
    open_sidecar_tab_entry(s, sidecar, backend, None, tx)
}

fn open_sidecar_tab_entry(
    s: &mut State,
    sidecar: codenomad_client::sidecars::SideCar,
    backend: Option<crate::backend::Backend>,
    bind: Option<&dyn Fn(&mut State)>,
    tx: &mut Tx,
) -> bool {
    let sidecar_id = sidecar.id.clone();
    let is_host_sidecar = bind.is_none();
    if s.workspace.is_none() {
        let opened = match backend {
            Some(backend) => {
                crate::preview::open_sidecar_with_backend(s, sidecar, backend, tx);
                true
            }
            None => crate::preview::open_sidecar(s, sidecar, tx),
        };
        if opened && is_host_sidecar {
            crate::launcher::remember_sidecar_recent(
                s,
                &sidecar_id,
                crate::launcher::recent::now_epoch_ms(),
            );
        }
        return opened;
    }
    let replace_blank = s
        .workspace
        .as_ref()
        .is_some_and(|ui| !busy(s) && matches!(ui.entries[ui.active].saved, Tab::Blank));
    if replace_blank {
        s.notifications.supersede_navigation();
        stash(s);
        let key = if let Some(ui) = &mut s.workspace {
            let item = &mut ui.entries[ui.active];
            item.saved = Tab::SideCar(sidecar.id.clone());
            item.selected_server = None;
            item.project = None;
            item.binding = None;
            item.cache = None;
            let key = item.key.clone();
            ui.changed();
            Some(key)
        } else {
            None
        };
        activate(s, tx);
        if let Some(key) = key {
            tx.scroll_into_view_in(
                rune_theme_codenomad::tabs::scroll::SCROLL_KEY,
                format!("t-{key}"),
            );
        }
        super::history_budget::enforce(s);
        capture(s);
    } else if can_new(s) {
        append_tab(s, Tab::SideCar(sidecar.id.clone()), tx);
    } else {
        return false;
    }
    if let Some(bind) = bind {
        bind(s);
        capture(s);
    }
    if let Some((_, opened)) = s
        .workspace
        .as_mut()
        .and_then(|ui| ui.sidecar_activation.as_mut())
    {
        *opened = true;
    }
    let opened = match backend {
        Some(backend) => {
            crate::preview::open_sidecar_with_backend(s, sidecar, backend, tx);
            true
        }
        None => crate::preview::open_sidecar(s, sidecar, tx),
    };
    if !opened
        && let Some((_, flag)) = s
            .workspace
            .as_mut()
            .and_then(|ui| ui.sidecar_activation.as_mut())
    {
        *flag = false;
    }
    if is_host_sidecar {
        crate::launcher::remember_sidecar_recent(
            s,
            &sidecar_id,
            crate::launcher::recent::now_epoch_ms(),
        );
    }
    true
}

fn append_tab(s: &mut State, tab: Tab, tx: &mut Tx) {
    append_tab_on_server(s, tab, None, tx);
}

pub(super) fn append_tab_on_server(
    s: &mut State,
    tab: Tab,
    server: Option<crate::launcher::saved_server::Selection>,
    tx: &mut Tx,
) {
    if !can_new(s) {
        return;
    }
    s.notifications.supersede_navigation();
    stash(s);
    let created_key = if let Some(ui) = &mut s.workspace {
        let key = format!("tab-{}", ui.next_key);
        let mut item = entry(key.clone(), tab);
        item.selected_server = server;
        ui.entries.push(item);
        ui.next_key += 1;
        ui.active = ui.entries.len() - 1;
        ui.changed();
        Some(key)
    } else {
        None
    };
    activate(s, tx);
    if let Some(key) = created_key {
        tx.scroll_into_view_in(
            rune_theme_codenomad::tabs::scroll::SCROLL_KEY,
            format!("t-{key}"),
        );
    }
    super::history_budget::enforce(s);
    capture(s);
}

pub(crate) fn server_browse_slot(s: &mut State, tx: &mut Tx) -> bool {
    let Some(ui) = &s.workspace else {
        return s
            .screen
            .launcher()
            .is_some_and(|l| l.project.is_none() && !l.pending);
    };
    if !ui.ready {
        return false;
    }
    if matches!(ui.entries[ui.active].saved, Tab::Blank) {
        return s.screen.launcher().is_some_and(|l| l.project.is_none());
    }
    if busy(s) {
        return false;
    }
    if let Some(key) = ui
        .entries
        .iter()
        .find(|item| matches!(item.saved, Tab::Blank))
        .map(|item| item.key.clone())
    {
        select(s, &key, tx);
    } else if can_new(s) {
        new_tab(s, tx);
    } else {
        return false;
    }
    true
}

/// Reorders a tab before or after another tab, preserving the active tab identity and persisting order.
pub(super) fn move_tab(
    s: &mut State,
    tab_id: &str,
    target_tab_id: &str,
    after: bool,
    tx: &mut Tx,
) -> bool {
    if busy(s) || tab_id == target_tab_id {
        return false;
    }
    let Some(ui) = &mut s.workspace else {
        return false;
    };
    let Some(from_index) = ui.entries.iter().position(|e| e.key == tab_id) else {
        return false;
    };
    if !ui.entries.iter().any(|e| e.key == target_tab_id) {
        return false;
    }
    let active_key = ui
        .entries
        .get(ui.active)
        .map(|e| e.key.clone())
        .unwrap_or_default();
    let moved = ui.entries.remove(from_index);
    let Some(target_index) = ui.entries.iter().position(|e| e.key == target_tab_id) else {
        ui.entries.insert(from_index, moved);
        return false;
    };
    let insert_at = if after {
        target_index + 1
    } else {
        target_index
    };
    if insert_at == from_index {
        ui.entries.insert(from_index, moved);
        return false;
    }
    ui.entries.insert(insert_at, moved);
    if let Some(active_index) = ui.entries.iter().position(|e| e.key == active_key) {
        ui.active = active_index;
    }
    ui.changed();
    tx.scroll_into_view_in(
        rune_theme_codenomad::tabs::scroll::SCROLL_KEY,
        format!("t-{tab_id}"),
    );
    true
}
pub fn can_close_active(s: &State) -> bool {
    s.workspace
        .as_ref()
        .is_some_and(|ui| !busy(s) && !close_blocked(s, ui.active))
}

pub fn can_switch_tabs(s: &State) -> bool {
    s.workspace
        .as_ref()
        .is_some_and(|ui| ui.entries.len() > 1 && !busy(s))
}

pub(super) fn path_basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|part| !part.is_empty())
        .unwrap_or(path)
}

impl Workspace {
    pub(crate) fn matches_primary_host(&self, server: Option<&str>) -> bool {
        match self.backend_id.as_deref() {
            None => true,
            Some("web" | "external") => self.server_id.as_deref() == server,
            Some(_) => false,
        }
    }

    pub(crate) fn sanitize_project_name(raw: &str) -> Option<String> {
        let mut out = String::new();
        let mut units = 0;
        for ch in raw
            .trim_start_matches(|c: char| c.is_whitespace() || c.is_control())
            .chars()
        {
            units += ch.len_utf16();
            if units > 256 {
                break;
            }
            out.push(if ch.is_control() { ' ' } else { ch });
        }
        out.truncate(out.trim_end().len());
        (!out.is_empty()).then_some(out)
    }
}

pub fn active_project_title(s: &State) -> Option<&str> {
    let (_, saved) = super::active_workspace(s)?;
    Some(
        saved
            .project_name
            .as_deref()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or(saved.folder.as_str()),
    )
}

pub fn tab_rename_seed(s: &State, tab_key: &str) -> Option<String> {
    let ui = s.workspace.as_ref()?;
    let entry = ui.entries.iter().find(|entry| entry.key == tab_key)?;
    let Tab::Workspace(saved) = &entry.saved else {
        return None;
    };
    Some(super::strip::project_title(entry, saved))
}

pub fn tab_folder(s: &State, tab_key: &str) -> Option<String> {
    let ui = s.workspace.as_ref()?;
    let (backend_id, server_id) = current_backend_scope(s);
    ui.entries
        .iter()
        .find(|entry| entry.key == tab_key)
        .and_then(|entry| match &entry.saved {
            Tab::Workspace(w)
                if w.backend_id == backend_id
                    && (backend_id.is_none() || w.server_id == server_id) =>
            {
                Some(w.folder.clone())
            }
            _ => None,
        })
}

impl Ui {
    pub(crate) fn inactive_recent_target(
        &self,
        key: &str,
    ) -> Option<(
        &str,
        &crate::backend::Backend,
        Option<&crate::launcher::saved_server::Selection>,
    )> {
        let entry = self.entries.iter().find(|entry| entry.key == key)?;
        let Tab::Workspace(w) = &entry.saved else {
            return None;
        };
        let backend = entry.binding.as_ref()?;
        let selected = entry.selected_server.as_ref();
        if w.temporary
            || backend.client.attestation_revoked()
            || backend.client.server_identity_mismatch()
            || backend.client.relayed() != selected.is_some()
            || selected.is_some_and(|server| {
                w.backend_id.as_ref() != Some(&server.profile.id) || w.server_id.is_none()
            })
            || w.server_id
                .as_deref()
                .is_some_and(|id| backend.client.server_identity() != Some(id))
        {
            return None;
        }
        Some((&w.folder, backend, selected))
    }
}

fn apply_folder_name(
    ui: &mut super::Ui,
    folder: &str,
    backend_id: &Option<String>,
    server_id: &Option<String>,
    raw_name: &str,
) -> bool {
    let next_name = Workspace::sanitize_project_name(raw_name);
    let mut changed = false;
    for entry in &mut ui.entries {
        if let Tab::Workspace(w) = &mut entry.saved
            && super::same_folder(&w.folder, folder)
            && &w.backend_id == backend_id
            && (backend_id.is_none() || &w.server_id == server_id)
            && w.project_name != next_name
        {
            w.project_name = next_name.clone();
            changed = true;
        }
    }
    for w in &mut ui.closed {
        if super::same_folder(&w.folder, folder)
            && &w.backend_id == backend_id
            && (backend_id.is_none() || &w.server_id == server_id)
            && w.project_name != next_name
        {
            w.project_name = next_name.clone();
            changed = true;
        }
    }
    if changed {
        ui.changed();
    }
    changed
}

pub fn rename_tab(s: &mut State, tab_key: &str, raw_name: &str) -> bool {
    let Some(ui) = &mut s.workspace else {
        return false;
    };
    let Some((folder, backend_id, server_id)) = ui
        .entries
        .iter()
        .find(|entry| entry.key == tab_key)
        .and_then(|entry| match &entry.saved {
            Tab::Workspace(w) => {
                Some((w.folder.clone(), w.backend_id.clone(), w.server_id.clone()))
            }
            Tab::Blank | Tab::SideCar(_) => None,
        })
    else {
        return false;
    };
    apply_folder_name(ui, &folder, &backend_id, &server_id, raw_name)
}

fn current_backend_scope(s: &State) -> (Option<String>, Option<String>) {
    s.screen
        .launcher()
        .map_or((None, None), super::backend_scope)
}

pub fn has_tab_key(s: &State, key: &str) -> bool {
    s.workspace.as_ref().is_some_and(|ui| ui.has_tab_key(key))
}

fn find_tab_preferring_active(ui: &Ui, matches: impl Fn(&super::Entry) -> bool) -> Option<String> {
    if let Some(active) = ui.entries.get(ui.active)
        && matches(active)
    {
        return Some(active.key.clone());
    }
    ui.entries
        .iter()
        .find(|entry| matches(entry))
        .map(|entry| entry.key.clone())
}

pub fn open_tab_for_workspace(s: &State, workspace_id: &str) -> Option<String> {
    let ui = s.workspace.as_ref()?;
    let (backend_id, server_id) = current_backend_scope(s);
    find_tab_preferring_active(ui, |entry| {
        let Tab::Workspace(w) = &entry.saved else {
            return false;
        };
        if w.backend_id != backend_id || (backend_id.is_some() && w.server_id != server_id) {
            return false;
        }
        entry
            .project
            .as_ref()
            .map(|p| p.id.as_str())
            .or(w.workspace_id.as_deref())
            == Some(workspace_id)
    })
}

pub fn open_tab_for_workspace_or_unbound_folder(
    s: &State,
    workspace_id: &str,
    folder: Option<&str>,
) -> Option<String> {
    open_tab_for_workspace(s, workspace_id).or_else(|| {
        let folder = folder?;
        let ui = s.workspace.as_ref()?;
        let (backend_id, server_id) = current_backend_scope(s);
        find_tab_preferring_active(ui, |entry| {
            let Tab::Workspace(w) = &entry.saved else {
                return false;
            };
            entry.project.is_none()
                && w.workspace_id.is_none()
                && super::same_folder(&w.folder, folder)
                && w.backend_id == backend_id
                && (backend_id.is_none() || w.server_id == server_id)
        })
    })
}

pub fn open_tab_for_folder(s: &State, folder: &str) -> Option<String> {
    let ui = s.workspace.as_ref()?;
    let (backend_id, server_id) = current_backend_scope(s);
    ui.entries.iter().find_map(|entry| match &entry.saved {
        Tab::Workspace(w)
            if super::same_folder(&w.folder, folder)
                && w.backend_id == backend_id
                && (backend_id.is_none() || w.server_id == server_id) =>
        {
            Some(entry.key.clone())
        }
        _ => None,
    })
}

pub(crate) fn open_tab_for_host_sidecar(s: &State, sidecar_id: &str) -> Option<String> {
    let ui = s.workspace.as_ref()?;
    ui.entries.iter().find_map(|entry| match &entry.saved {
        Tab::SideCar(id) if entry.remote_sidecar.is_none() && id == sidecar_id => {
            Some(entry.key.clone())
        }
        _ => None,
    })
}

impl Ui {
    pub(crate) fn device_sidecar_name(
        &self,
        backend: Option<&crate::backend::Backend>,
        id: &str,
    ) -> Option<String> {
        let b = backend?;
        self.entries.iter().find_map(|e| {
            let (item, owner) = e.remote_sidecar.as_ref()?;
            (item.id == id && same_remote_server(owner, b)).then(|| item.name.clone())
        })
    }

    pub(crate) fn device_history_key(&self, tab: &str, paired: bool) -> Option<String> {
        let Tab::Workspace(w) = &self.entries.iter().find(|e| e.key == tab)?.saved else {
            return None;
        };
        let profile = w
            .backend_id
            .as_deref()
            .filter(|id| !matches!(*id, "external" | "web"))
            .unwrap_or("");
        if profile.is_empty() && !paired {
            return None;
        }
        Some(crate::launcher::device_tabs::key(
            profile,
            w.server_id.as_deref()?,
            &w.folder,
            false,
        ))
    }

    pub(crate) fn device_tab_index(&self, tab: &str) -> Option<usize> {
        self.entries.iter().position(|e| e.key == tab)
    }

    pub(crate) fn device_tab_key(
        &self,
        profile: &str,
        server: &str,
        path: &str,
        sidecar: bool,
    ) -> Option<String> {
        self.entries.iter().find_map(|e| {
            let matches = match &e.saved {
                Tab::Workspace(w) if !sidecar => {
                    let same = if profile.is_empty() {
                        e.selected_server.is_none() && w.matches_primary_host(Some(server))
                    } else {
                        w.backend_id.as_deref() == Some(profile)
                            && w.server_id.as_deref() == Some(server)
                    };
                    same && super::same_folder(&w.folder, path)
                }
                Tab::SideCar(id) if sidecar && id == path => match &e.remote_sidecar {
                    None => profile.is_empty(),
                    Some((_, b)) => {
                        !profile.is_empty()
                            && b.client.server_identity() == Some(server)
                            && b.base.ends_with(&format!("/api/backends/{profile}/"))
                    }
                },
                _ => false,
            };
            matches.then(|| e.key.clone())
        })
    }

    pub(crate) fn mobile_open_tabs(
        &self,
        host: &str,
        previous: Option<u64>,
    ) -> Option<(u64, serde_json::Value)> {
        if !self.ready || Some(self.revision) == previous {
            return None;
        }
        let rows: Vec<_> = self
            .entries
            .iter()
            .filter_map(|e| {
                let (profile, server, path, name, sidecar) = match &e.saved {
                    Tab::Workspace(w)
                        if !w.temporary && !e.project.as_ref().is_some_and(|p| p.temporary) =>
                    {
                        let profile = w
                            .backend_id
                            .as_deref()
                            .filter(|id| !matches!(*id, "external" | "web"))
                            .unwrap_or("");
                        let server = w.server_id.as_deref()?;
                        if profile.is_empty() && server != host {
                            return None;
                        }
                        (
                            profile,
                            server,
                            w.folder.as_str(),
                            w.project_name.as_deref().unwrap_or(""),
                            false,
                        )
                    }
                    Tab::SideCar(id) => match &e.remote_sidecar {
                        None => ("", host, id.as_str(), id.as_str(), true),
                        Some((item, b)) => (
                            b.base.trim_end_matches('/').rsplit('/').next()?,
                            b.client.server_identity()?,
                            id.as_str(),
                            item.name.as_str(),
                            true,
                        ),
                    },
                    _ => return None,
                };
                let key = crate::launcher::device_tabs::key(profile, server, path, sidecar);
                Some(serde_json::json!({
                    "key":key, "profile":profile, "server":server,
                    "path":path, "name":name, "sidecar":sidecar
                }))
            })
            .collect();
        Some((self.revision, serde_json::Value::Array(rows)))
    }

    pub(crate) fn update_remote_sidecar(
        &mut self,
        backend: &crate::backend::Backend,
        id: &str,
        updated: Option<&codenomad_client::sidecars::SideCar>,
    ) {
        let mut renamed = false;
        for entry in &mut self.entries {
            if let Some((item, owner)) = &mut entry.remote_sidecar
                && item.id == id
                && same_remote_server(owner, backend)
            {
                entry.remote_sidecar_removed = updated.is_none();
                if let Some(updated) = updated {
                    renamed |= item.name != updated.name;
                    *item = updated.clone();
                }
            }
        }
        if renamed {
            self.changed();
        }
    }
}

pub(crate) fn open_tab_for_remote_sidecar(
    s: &State,
    server: &crate::backend::Backend,
    sidecar_id: &str,
) -> Option<String> {
    let ui = s.workspace.as_ref()?;
    ui.entries.iter().find_map(|entry| match &entry.saved {
        Tab::SideCar(id)
            if id == sidecar_id
                && entry
                    .remote_sidecar
                    .as_ref()
                    .is_some_and(|(_, backend)| same_remote_server(backend, server)) =>
        {
            Some(entry.key.clone())
        }
        _ => None,
    })
}

pub(crate) fn open_host_sidecar_tabs(s: &State) -> Vec<(String, String)> {
    let Some(ui) = s.workspace.as_ref() else {
        return Vec::new();
    };
    ui.entries
        .iter()
        .filter_map(|entry| match &entry.saved {
            Tab::SideCar(id) if entry.remote_sidecar.is_none() => {
                Some((id.clone(), entry.key.clone()))
            }
            _ => None,
        })
        .collect()
}

pub fn workspace_recent_folders(s: &State) -> Vec<(String, Option<String>, bool, Option<String>)> {
    let Some(ui) = s.workspace.as_ref() else {
        return Vec::new();
    };
    let (backend_id, server_id) = current_backend_scope(s);
    let matches_scope = |w: &Workspace| {
        w.backend_id == backend_id && (backend_id.is_none() || w.server_id == server_id)
    };
    let mut rows = Vec::new();
    for entry in &ui.entries {
        if let Tab::Workspace(w) = &entry.saved
            && matches_scope(w)
        {
            rows.push((
                w.folder.clone(),
                w.project_name.clone(),
                w.temporary || entry.project.as_ref().is_some_and(|p| p.temporary),
                Some(entry.key.clone()),
            ));
        }
    }
    for w in ui.closed.iter().rev() {
        if matches_scope(w) && !w.view.hidden_from_recents {
            rows.push((w.folder.clone(), w.project_name.clone(), w.temporary, None));
        }
    }
    rows
}

pub fn hidden_temporary_recent_folders(s: &State) -> Vec<String> {
    let Some(ui) = s.workspace.as_ref() else {
        return Vec::new();
    };
    let (backend_id, server_id) = current_backend_scope(s);
    ui.closed
        .iter()
        .filter(|w| {
            w.temporary
                && w.view.hidden_from_recents
                && w.backend_id == backend_id
                && (backend_id.is_none() || w.server_id == server_id)
        })
        .map(|w| w.folder.clone())
        .collect()
}

fn primary_host_backend_scope(s: &State) -> (Option<String>, Option<String>) {
    s.screen
        .launcher()
        .map_or((None, None), super::primary_backend_scope)
}

pub fn local_temporary_recent_folder(s: &State, folder: &str) -> bool {
    let (backend_id, server_id) = primary_host_backend_scope(s);
    let matches = |w: &Workspace| {
        w.backend_id == backend_id
            && (backend_id.is_none() || w.server_id == server_id)
            && super::same_folder(&w.folder, folder)
    };
    s.workspace.as_ref().is_some_and(|ui| {
        ui.entries.iter().any(|e| {
            matches!(&e.saved, Tab::Workspace(w) if matches(w)
                && (w.temporary || e.project.as_ref().is_some_and(|p| p.temporary)))
        }) || ui.closed.iter().any(|w| w.temporary && matches(w))
    }) || s.screen.launcher().is_some_and(|l| {
        crate::launcher::saved_server::host_projects(l)
            .iter()
            .any(|p| p.temporary && super::same_folder(&p.path, folder))
    })
}

pub fn rename_folder(s: &mut State, folder: &str, raw_name: &str) -> bool {
    let (backend_id, server_id) = current_backend_scope(s);
    let Some(ui) = &mut s.workspace else {
        return false;
    };
    apply_folder_name(ui, folder, &backend_id, &server_id, raw_name)
}

pub fn remove_closed_recent(s: &mut State, folder: &str) -> bool {
    let (backend_id, server_id) = current_backend_scope(s);
    let Some(ui) = &mut s.workspace else {
        return false;
    };
    normalize_closed_parallel_vecs(ui);
    let mut changed = false;
    for index in (0..ui.closed.len()).rev() {
        let w = &mut ui.closed[index];
        if !super::same_folder(&w.folder, folder)
            || w.backend_id != backend_id
            || (backend_id.is_some() && w.server_id != server_id)
        {
            continue;
        }
        if !w.view.has_pending_inputs() && !w.has_saved_draft() && w.attachment_parts.is_empty() {
            ui.closed.remove(index);
            ui.closed_restored.remove(index);
            ui.closed_derived_from.remove(index);
            ui.closed_unconfirmed_attempts.remove(index);
            changed = true;
        } else {
            changed |= !std::mem::replace(&mut w.view.hidden_from_recents, true);
        }
    }
    if changed {
        ui.changed();
    }
    changed
}

pub fn close(s: &mut State, id: &str, tx: &mut Tx) {
    close_with_uuid(s, id, tx, || codenomad_client::http::random_uuid_v4().ok());
}

pub(super) fn close_with_uuid(
    s: &mut State,
    id: &str,
    tx: &mut Tx,
    next_uuid: impl FnMut() -> Option<String>,
) {
    crate::shell::Panels::dismiss_outside(s, tx);
    capture(s);
    if busy(s) {
        return;
    }
    let Some(index) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.iter().position(|e| e.key == id))
    else {
        return;
    };
    if close_blocked(s, index) {
        return;
    }
    if super::temporary::temporary_tab_info(s, id).is_some() {
        let _ = crate::shell::temporary::request_close(s, id, tx);
        return;
    }
    let can_restore_unopened_temporary = s.workspace.as_ref().is_some_and(|ui| {
        if ui.active == index {
            return false;
        }
        let Some(entry) = ui.entries.get(index) else {
            return false;
        };
        if entry.binding.is_some() || entry.project.is_some() || entry.cache.is_some() {
            return false;
        }
        let Tab::Workspace(saved) = &entry.saved else {
            return false;
        };
        if !saved.temporary || saved.folder.trim().is_empty() {
            return false;
        }
        s.screen.launcher().is_some_and(|l| {
            l.saved_server.is_none()
                && !l.authentication_required
                && l.connection.as_ref().is_some_and(|backend| {
                    backend.client.supports("temporary-workspaces")
                        && !(l.server_id.is_none() && backend.client.needs_capability_recheck())
                })
                && crate::launcher::matches_saved_backend(l, saved)
        })
    });
    if can_restore_unopened_temporary {
        select(s, id, tx);
        crate::shell::temporary::queue_close_after_restore(s, id);
        return;
    }
    close_ordinary_with_uuid(s, id, tx, next_uuid);
}

pub fn close_ordinary(s: &mut State, id: &str, tx: &mut Tx) {
    close_ordinary_with_uuid(s, id, tx, || codenomad_client::http::random_uuid_v4().ok());
}

fn close_ordinary_with_uuid(
    s: &mut State,
    id: &str,
    tx: &mut Tx,
    next_uuid: impl FnMut() -> Option<String>,
) {
    capture(s);
    if busy(s) {
        return;
    }
    let Some(index) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.iter().position(|e| e.key == id))
    else {
        return;
    };
    if close_blocked(s, index) {
        return;
    }
    detach_entry(s, id, true, true, tx, next_uuid);
}

pub(super) fn detach_local_without_release(
    s: &mut State,
    id: &str,
    keep_drafts: bool,
    tx: &mut Tx,
) {
    detach_entry(s, id, keep_drafts, false, tx, || {
        codenomad_client::http::random_uuid_v4().ok()
    });
}

fn detach_entry(
    s: &mut State,
    id: &str,
    keep_drafts: bool,
    release_on_server: bool,
    tx: &mut Tx,
    mut next_uuid: impl FnMut() -> Option<String>,
) {
    let Some(index) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.iter().position(|e| e.key == id))
    else {
        return;
    };
    let active = s.workspace.as_ref().is_some_and(|ui| ui.active == index);
    if keep_drafts {
        // Drain queued confirmations on the closing tab (active or cached inactive) before capturing
        // or recovering drafts from an ingress session.deleted hook so an already-confirmed prompt is
        // never resurrected.
        let closing_incoming_deleted = if active {
            crate::chat::events::drain_active_incoming_deleted(s)
        } else {
            super::observation::drain_inactive_for_close(s, index)
        };
        capture(s);
        let _ = super::drafts::drain_window_deleted_sessions_closing_with_uuid(
            s,
            Some(index),
            &mut next_uuid,
        );
        let active_visit_deleted: Vec<String> = if active {
            s.screen
                .launcher_mut()
                .map(|l| l.visits.poll_checks().deleted)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let pending_deleted: std::collections::BTreeSet<String> = s
            .workspace
            .as_mut()
            .map(|ui| {
                let mut ids: std::collections::BTreeSet<String> =
                    active_visit_deleted.into_iter().collect();
                let scope = ui.entries.get(index).and_then(|entry| match &entry.saved {
                    Tab::Workspace(saved) => Some(super::ProjectScope::from_workspace(saved)),
                    Tab::Blank | Tab::SideCar(_) => None,
                });
                if let Some(scope) = scope.as_ref() {
                    for (c_scope, c_id) in &ui.closed_pending_deleted {
                        if c_scope.same_scope(scope) {
                            ids.insert(c_id.clone());
                        }
                    }
                }
                if let Some(entry) = ui.entries.get_mut(index) {
                    ids.extend(entry.visits.poll_checks().deleted);
                    if closing_incoming_deleted
                        && let Tab::Workspace(saved) = &entry.saved
                        && let Some(active_id) = saved.active_session_id.as_deref()
                    {
                        ids.insert(active_id.to_owned());
                    }
                    ids.extend(std::mem::take(&mut entry.pending_deleted));
                }
                ids
            })
            .unwrap_or_default();
        let mut deferred = false;
        for deleted_id in pending_deleted {
            let outcome = super::drafts::recover_missing_session_draft_closing_with_uuid(
                s,
                index,
                &deleted_id,
                &mut next_uuid,
            );
            if outcome.deferred {
                if let Some(ui) = &mut s.workspace
                    && let Some(entry) = ui.entries.get_mut(index)
                {
                    entry.pending_deleted.insert(deleted_id);
                }
                deferred = true;
            }
        }
        if deferred {
            if let Some(ui) = &mut s.workspace
                && let Some(entry) = ui.entries.get_mut(index)
                && !entry.closing_deferred
            {
                entry.closing_deferred = true;
                ui.changed();
                ui.stage_with_stashed(s.temporary.stashed_for_snapshot());
            }
            return;
        }
        if let Some(ui) = &mut s.workspace
            && let Some(entry) = ui.entries.get_mut(index)
        {
            entry.closing_deferred = false;
        }
    }
    if active {
        s.notifications.supersede_navigation();
        stash(s);
    }
    crate::composer::recall::forget_tab(s, id);
    crate::preview::on_tab_closed(s, id);
    super::idle_markers::flush_before_close(s, index, release_on_server);
    let Some(ui) = &mut s.workspace else {
        return;
    };
    let mut removed = ui.entries.remove(index);
    if let Some(in_flight) = removed.background_restore.take() {
        ui.openings.revoke_intent(in_flight.intent());
    }
    if let Some(cache) = &mut removed.cache {
        cache.retain_confirmed_shell_on_close(&mut s.command_receipts);
    }
    let (removed_binding, removed_project) = (removed.binding.take(), removed.project.take());
    let removed_workspace_id =
        removed_project
            .as_ref()
            .map(|p| p.id.clone())
            .or_else(|| match &removed.saved {
                Tab::Workspace(w) => w.workspace_id.clone(),
                _ => None,
            });
    if let Some(workspace_id) = removed_workspace_id.as_deref()
        && !ui.entries.iter().any(|entry| {
            entry
                .project
                .as_ref()
                .map(|p| p.id.as_str())
                .or_else(|| match &entry.saved {
                    Tab::Workspace(w) => w.workspace_id.as_deref(),
                    _ => None,
                })
                == Some(workspace_id)
        })
    {
        s.session_snapshots.remove_workspace(workspace_id);
    }
    let next_active = selection_after_removal(ui, index);
    s.notifications.forget_tab(id);
    let (propagate_to_active, propagate_locks) =
        if let Tab::Workspace(saved) = std::mem::replace(&mut removed.saved, Tab::Blank) {
            archive_or_purge_closed_workspace(ui, removed, saved, keep_drafts, active, next_active)
        } else {
            (None, Vec::new())
        };
    let release_target = if release_on_server {
        removed_binding.zip(removed_project)
    } else {
        None
    };
    propagate_closed_locks_to_entries(ui, &propagate_locks);
    if ui.entries.is_empty() {
        ui.entries
            .push(entry(format!("tab-{}", ui.next_key), Tab::Blank));
        ui.next_key += 1;
    }
    ui.active = next_active;
    ui.changed();
    if let Some((backend, project)) = release_target {
        crate::shell::blank_cleanup::abort_for_project(s, &project.id);
        platform::spawn(async move {
            let _ = backend.release_project(&project.id).await;
        });
    }
    if let Some(attempt_id) = propagate_to_active
        && s.composer.unconfirmed_state().is_none()
    {
        s.composer
            .restore_unconfirmed(crate::composer::UnconfirmedPrompt::locked(attempt_id));
    }
    if active {
        activate(s, tx);
        poll_sidecar_activation(s, tx);
    } else {
        tx.instant();
    }
    super::history_budget::enforce(s);
    capture(s);
}

pub(super) fn selection_after_removal(ui: &Ui, index: usize) -> usize {
    match index.cmp(&ui.active) {
        std::cmp::Ordering::Less => ui.active - 1,
        std::cmp::Ordering::Greater => ui.active,
        std::cmp::Ordering::Equal => ui
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.last_selected > 0)
            .max_by_key(|(_, entry)| entry.last_selected)
            .map_or_else(|| index.saturating_sub(1), |(index, _)| index),
    }
}

pub(super) fn normalize_closed_parallel_vecs(ui: &mut Ui) {
    while ui.closed_restored.len() < ui.closed.len() {
        let idx = ui.closed_restored.len();
        let w = &ui.closed[idx];
        let keys: std::collections::HashSet<String> = w
            .drafts
            .iter()
            .filter_map(|(id, text)| (!text.is_empty()).then_some(id.clone()))
            .chain(w.attachment_drafts.iter().cloned())
            .chain(w.attachment_parts.keys().cloned())
            .collect();
        ui.closed_restored.push(keys);
    }
    while ui.closed_restored.len() > ui.closed.len() {
        ui.closed_restored.pop();
    }
    while ui.closed_derived_from.len() < ui.closed.len() {
        ui.closed_derived_from.push(Default::default());
    }
    while ui.closed_derived_from.len() > ui.closed.len() {
        ui.closed_derived_from.pop();
    }
    while ui.closed_unconfirmed_attempts.len() < ui.closed.len() {
        ui.closed_unconfirmed_attempts.push(Default::default());
    }
    while ui.closed_unconfirmed_attempts.len() > ui.closed.len() {
        ui.closed_unconfirmed_attempts.pop();
    }
}

pub(super) fn purge_closed_scope(
    ui: &mut Ui,
    scope: &super::ProjectScope,
    extra_sessions: impl IntoIterator<Item = String>,
) {
    let other_open = ui
        .entries
        .iter()
        .any(|entry| matches!(&entry.saved, Tab::Workspace(other) if scope.matches(other)));
    if other_open {
        return;
    }
    normalize_closed_parallel_vecs(ui);
    let mut purge_sessions: std::collections::BTreeSet<String> =
        extra_sessions.into_iter().collect();
    let mut i = 0;
    while i < ui.closed.len() {
        if scope.matches(&ui.closed[i]) {
            let dropped = ui.closed.remove(i);
            purge_sessions.extend(dropped.drafts.into_keys());
            purge_sessions.extend(dropped.active_session_id);
            ui.closed_restored.remove(i);
            ui.closed_derived_from.remove(i);
            purge_sessions.extend(ui.closed_unconfirmed_attempts.remove(i).into_keys());
        } else {
            i += 1;
        }
    }
    ui.closed_pending_deleted
        .retain(|(s, _)| !s.same_scope(scope));
    ui.forget_closed_unconfirmed_for_project_scope(scope);
    for session_id in purge_sessions {
        ui.forget_closed_unconfirmed_for_scope(scope, &session_id);
    }
}

pub(super) fn propagate_closed_locks_to_entries(
    ui: &mut Ui,
    propagate_locks: &[(Workspace, String, String)],
) {
    for (saved, session_id, attempt_id) in propagate_locks {
        for entry in &mut ui.entries {
            if matches!(&entry.saved, Tab::Workspace(current) if same_project(current, saved)
                && current.active_session_id.as_deref() == Some(session_id.as_str()))
                && let Some(cache) = &mut entry.cache
            {
                cache.restore_unconfirmed(crate::composer::UnconfirmedPrompt::locked(
                    attempt_id.clone(),
                ));
            }
        }
    }
}

pub(super) fn archive_or_purge_closed_workspace(
    ui: &mut Ui,
    removed: super::Entry,
    mut saved: Workspace,
    keep_drafts: bool,
    active: bool,
    next_active: usize,
) -> (Option<String>, Vec<(Workspace, String, String)>) {
    let mut propagate_to_active: Option<String> = None;
    let mut propagate_locks: Vec<(Workspace, String, String)> = Vec::new();
    let active_matches = |ui: &Ui, saved: &Workspace, session_id: &str| {
        !active
            && ui.entries.get(next_active).is_some_and(|entry| {
                matches!(&entry.saved, Tab::Workspace(current) if same_project(current, saved)
                    && current.active_session_id.as_deref() == Some(session_id))
            })
    };
    if keep_drafts {
        let mut closed_unconfirmed_attempts: std::collections::BTreeMap<String, String> =
            Default::default();
        // Preserve unconfirmed attempt locks alongside the archived drafts.
        for (session_id, live) in &removed.live_drafts {
            if !removed.pending_drafts.contains(session_id)
                && let Some(unconfirmed) = live.unconfirmed_state()
            {
                let attempt_id = unconfirmed.id().to_owned();
                if !unconfirmed.is_edited() {
                    closed_unconfirmed_attempts.insert(session_id.clone(), attempt_id.clone());
                }
                ui.remember_closed_unconfirmed(&saved, session_id.clone(), unconfirmed.clone());
                propagate_locks.push((saved.clone(), session_id.clone(), attempt_id.clone()));
                if active_matches(ui, &saved, session_id) {
                    propagate_to_active = Some(attempt_id);
                }
            }
        }
        if let Some(session_id) = &saved.active_session_id
            && !removed.pending_drafts.contains(session_id)
            && let Some(unconfirmed) = removed.cache.as_ref().and_then(Cache::unconfirmed_state)
        {
            let attempt_id = unconfirmed.id().to_owned();
            if !unconfirmed.is_edited() {
                closed_unconfirmed_attempts.insert(session_id.clone(), attempt_id.clone());
            }
            ui.remember_closed_unconfirmed(&saved, session_id.clone(), unconfirmed.clone());
            propagate_locks.push((saved.clone(), session_id.clone(), attempt_id.clone()));
            if active_matches(ui, &saved, session_id) {
                propagate_to_active = Some(attempt_id);
            }
        }
        // Undelivered copies still belong to their closed source.
        saved
            .drafts
            .retain(|id, _| !removed.pending_drafts.contains(id));
        saved
            .attachment_drafts
            .retain(|id| !removed.pending_drafts.contains(id));
        saved
            .attachment_parts
            .retain(|id, _| !removed.pending_drafts.contains(id));
        // Exclude untouched restored copies already superseded by a previously closed sibling.
        for id in &removed.superseded_on_delete {
            if removed.restored_drafts.contains_key(id) {
                saved.drafts.remove(id);
                saved.attachment_drafts.remove(id);
                saved.attachment_parts.remove(id);
            }
        }
        // Apply clear authority against matching restored copies in ui.closed and open siblings
        // directly instead of writing blanket "" tombstones that could overwrite independent drafts.
        normalize_closed_parallel_vecs(ui);
        let scope = super::ProjectScope::from_workspace(&saved);
        for id in removed.pending_deleted {
            if !ui
                .closed_pending_deleted
                .iter()
                .any(|(existing_scope, existing_id)| {
                    existing_scope.same_scope(&scope) && existing_id == &id
                })
            {
                ui.closed_pending_deleted.push((scope.clone(), id));
            }
        }
        for (id, auth) in &removed.clear_authority {
            if !removed.cleared.contains(id) || removed.pending_drafts.contains(id) {
                continue;
            }
            for (idx, closed_w) in ui.closed.iter_mut().enumerate() {
                if !super::same_project(&saved, closed_w) {
                    continue;
                }
                if !ui.closed_restored[idx].contains(id) {
                    continue;
                }
                let copy = super::drafts::DraftCopy::from_workspace(closed_w, id);
                if auth.matches_restored(copy.as_ref()) {
                    closed_w.drafts.remove(id);
                    closed_w.attachment_drafts.remove(id);
                    closed_w.attachment_parts.remove(id);
                    ui.closed_restored[idx].remove(id);
                    ui.closed_derived_from[idx].remove(id);
                    ui.closed_unconfirmed_attempts[idx].remove(id);
                }
            }
            for other in &mut ui.entries {
                if !matches!(&other.saved, Tab::Workspace(w) if super::same_project(&saved, w)) {
                    continue;
                }
                if auth.matches_restored(other.restored_drafts.get(id)) {
                    other.superseded_on_delete.insert(id.clone());
                }
            }
        }
        let mut sync_keys: std::collections::BTreeSet<String> =
            removed.pending_drafts.iter().cloned().collect();
        sync_keys.extend(saved.drafts.keys().cloned());
        sync_keys.extend(saved.attachment_drafts.iter().cloned());
        sync_keys.extend(saved.attachment_parts.keys().cloned());
        sync_keys.extend(removed.clear_authority.keys().cloned());
        let restored_keys: std::collections::HashSet<String> = removed
            .restored_drafts
            .keys()
            .filter(|id| !removed.pending_drafts.contains(*id))
            .cloned()
            .collect();
        let derived_from: std::collections::BTreeMap<String, super::drafts::DraftCopy> = removed
            .derived_from
            .into_iter()
            .filter(|(id, _)| !removed.pending_drafts.contains(id))
            .collect();
        saved.view.archived_for_prompt_receipts |= saved.view.has_pending_inputs();
        ui.closed.push(saved);
        ui.closed_restored.push(restored_keys);
        ui.closed_derived_from.push(derived_from);
        ui.closed_unconfirmed_attempts
            .push(closed_unconfirmed_attempts);
        let evicted = if ui
            .closed
            .iter()
            .filter(|saved| !saved.view.has_pending_inputs())
            .count()
            > super::super::MAX_RECENT_ARCHIVES
            && let Some(index) = ui
                .closed
                .iter()
                .position(|saved| !saved.view.has_pending_inputs())
        {
            let old = ui.closed.remove(index);
            ui.closed_restored.remove(index);
            ui.closed_derived_from.remove(index);
            ui.closed_unconfirmed_attempts.remove(index);
            let old_scope = super::ProjectScope::from_workspace(&old);
            let old_keys: std::collections::BTreeSet<String> = old
                .drafts
                .keys()
                .chain(old.attachment_drafts.iter())
                .chain(old.attachment_parts.keys())
                .cloned()
                .collect();
            Some((old_scope, old_keys))
        } else {
            None
        };
        let entries = &ui.entries;
        let closed = &ui.closed;
        ui.closed_pending_deleted.retain(|(s, id)| {
            closed.iter().any(|w| {
                s.matches(w)
                    && (w.drafts.get(id).is_some_and(|t| !t.is_empty())
                        || w.attachment_drafts.contains(id)
                        || w.attachment_parts.contains_key(id))
            }) || entries
                .iter()
                .any(|e| matches!(&e.saved, Tab::Workspace(w) if s.matches(w)))
        });
        for id in &sync_keys {
            super::drafts::sync_pending_closed_projections(ui, &scope, id);
        }
        if let Some((old_scope, old_keys)) = evicted {
            for id in &old_keys {
                super::drafts::sync_pending_closed_projections(ui, &old_scope, id);
            }
        }
    } else {
        let scope = super::ProjectScope::from_workspace(&saved);
        purge_closed_scope(
            ui,
            &scope,
            removed
                .live_drafts
                .into_keys()
                .chain(saved.active_session_id),
        );
    }
    (propagate_to_active, propagate_locks)
}
pub(super) fn close_blocked(s: &State, index: usize) -> bool {
    let Some(ui) = &s.workspace else {
        return false;
    };
    if s.documents.has_tab_edits(&ui.entries[index].key) {
        return true;
    }
    if ui.entries[index].has_unsaved_large_drafts() {
        return true;
    }
    if let Tab::Workspace(saved) = &ui.entries[index].saved {
        let mut added = std::collections::BTreeSet::new();
        for (session_id, live) in &ui.entries[index].live_drafts {
            if !ui.entries[index].pending_drafts.contains(session_id)
                && live.unconfirmed_id().is_some()
                && !ui.has_closed_unconfirmed_for(saved, session_id)
            {
                added.insert(session_id.as_str());
            }
        }
        if let Some(session_id) = saved.active_session_id.as_deref()
            && !ui.entries[index].pending_drafts.contains(session_id)
            && !ui.has_closed_unconfirmed_for(saved, session_id)
        {
            let active_unconfirmed = if ui.active == index {
                s.composer.unconfirmed_id().is_some()
            } else {
                ui.entries[index]
                    .cache
                    .as_ref()
                    .and_then(Cache::unconfirmed_id)
                    .is_some()
            };
            if active_unconfirmed {
                added.insert(session_id);
            }
        }
        if !added.is_empty()
            && ui.closed_unconfirmed_count() + added.len() > super::MAX_UNCONFIRMED_LOCKS
        {
            return true;
        }
    }
    if ui.active == index {
        s.composer.blocks_tab_close() || crate::agent::navigation_blocked(s)
    } else {
        ui.entries[index]
            .cache
            .as_ref()
            .is_some_and(Cache::tab_close_blocked)
    }
}
