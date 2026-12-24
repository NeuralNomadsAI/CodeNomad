use super::super::{Launcher, State, TextEdit, Tx, connection, device_tabs, meta, remote_sidecars};
use super::{Selection, capture_connection, connect::connect_with, host::has_restorable_home};
use codenomad_client::settings::servers::{RemoteServerProfile, same_destination};

impl Launcher {
    pub(crate) fn capture_saved_server(&self) -> Option<Selection> {
        let mut selected = self.saved_server.clone()?;
        selected.connection = capture_connection(self);
        selected.username = TextEdit::default();
        selected.pairing = TextEdit::default();
        selected.info_open = false;
        Some(selected)
    }

    pub(crate) fn activate_saved_server(&mut self, selected: Option<Selection>) -> bool {
        activate(self, selected)
    }
}

pub(crate) fn activate(l: &mut Launcher, selected: Option<Selection>) -> bool {
    clear_device_selection(l);
    if l.saved_server.is_none() && selected.is_none() {
        return false;
    }
    let reuse = matches!(
        (
            l.saved_server.as_ref(),
            selected.as_ref(),
            l.connection.as_ref(),
            l.server_id.as_deref(),
        ),
        (Some(current), Some(next), Some(active_conn), Some(active_server))
            if same_destination(&current.profile, &next.profile)
                && !l.authentication_required
                && !l.password_required
                && next
                    .expected_server
                    .as_deref()
                    .is_none_or(|expected| expected == active_server)
                && next.connection.as_ref().is_none_or(|conn| {
                    conn.server == active_server
                        && active_conn.client.same_connection(&conn.backend.client)
                })
    );
    if reuse {
        if let Some(mut next) = selected {
            if l.projects.is_empty()
                && let Some(conn) = &next.connection
            {
                l.projects = conn.projects.clone();
            }
            if let Some(current) = &l.saved_server {
                next.recent_folders = current.recent_folders.clone();
            }
            connection::watch_catalogue(l);
            next.connection = capture_connection(l);
            l.saved_server = Some(next);
        }
        return false;
    }
    if let Some(pending) = l.pending_selection.as_mut() {
        pending.clear_warm(None);
    }
    if l.saved_server.is_none() {
        l.home_server = capture_connection(l);
    }
    let display = selected
        .as_ref()
        .map(|selected| selected.profile.base_url.clone());
    let connection = match &selected {
        Some(selected) => selected.connection.clone(),
        None => l.home_server.clone(),
    };
    l.saved_server = selected;
    #[cfg(not(target_arch = "wasm32"))]
    {
        l.access_request = Default::default();
    }
    l.connection = connection.as_ref().map(|c| c.backend.clone());
    if let (Some(server), Some(backend)) = (&mut l.saved_server, &l.connection)
        && let Some(snapshot) = l
            .recent_writes
            .iter()
            .find_map(|q| q.saved_snapshot(backend))
    {
        server.recent_folders = snapshot;
    }
    l.server_id = connection.as_ref().map(|c| c.server.clone());
    l.version_meta = connection.as_ref().and_then(|c| c.version_meta.clone());
    l.projects = connection.map_or_else(Vec::new, |c| c.projects);
    l.address = TextEdit::new(
        display
            .or_else(|| l.connection.as_ref().map(|b| b.base.clone()))
            .unwrap_or_default(),
    );
    l.password = TextEdit::default();
    l.password_required = false;
    l.authentication_required = false;
    l.error = None;
    l.catalogue_watch = None;
    l.workspace_stream_generation = 0;
    l.detached_reconcile = None;
    l.detached_reconcile_trailing = false;
    l.failed_detached_workspaces.clear();
    l.projects_refresh = None;
    l.projects_stale = false;
    l.remote_recents = Default::default();
    l.remote_recents.requested = l.saved_server.is_some() && l.connection.is_some();
    l.recent_query = TextEdit::default();
    l.custom_names.clear();
    l.removed_recents.clear();
    l.clone.reset_for_connection_change();
    if l.project.is_some() {
        l.server_add.reset();
    }
    l.disconnected.clear();
    l.connection_generation = l.connection_generation.wrapping_add(1);
    connection::watch_catalogue(l);
    true
}

pub(crate) fn select(
    s: &mut State,
    profile: RemoteServerProfile,
    allow_secrets: bool,
    tx: &mut Tx,
) -> bool {
    select_for(s, profile, allow_secrets, false, tx)
}

pub(in crate::launcher) fn select_for(
    s: &mut State,
    profile: RemoteServerProfile,
    allow_secrets: bool,
    browse: bool,
    tx: &mut Tx,
) -> bool {
    if !s.screen.launcher().is_some_and(has_restorable_home)
        || !crate::workspace::server_browse_slot(s, tx)
    {
        return false;
    }
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    if !has_restorable_home(l) {
        return false;
    }
    let target_id = profile.id.clone();
    if l.saved_server
        .as_ref()
        .is_some_and(|selected| same_destination(&selected.profile, &profile))
    {
        if l.connection.is_none() && !l.pending {
            connect_with(l, false, browse);
        }
        return true;
    }
    let intent = current_intent(s);
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    if l.project.is_none() {
        #[cfg(not(target_arch = "wasm32"))]
        if l.access_request.active() && !l.access_request.cancel_wait() {
            return false;
        }
        cancel_connection(l, &intent);
    }
    if l.pending || l.managed_renewal.is_some() {
        return false;
    }
    let switched = activate(
        l,
        Some(Selection {
            profile,
            connection: None,
            allow_secrets,
            expected_server: None,
            recent_folders: Default::default(),
            username: TextEdit::default(),
            pairing: TextEdit::default(),
            info_open: false,
        }),
    );
    l.folder = TextEdit::default();
    connect_with(l, false, browse);
    if switched {
        s.session_snapshots.clear();
    }
    s.show_launcher();
    tx.focus(
        format!("launcher-saved-server-{target_id}"),
        tx.focus_visible(),
    );
    true
}

pub(crate) fn back(s: &mut State, tx: &mut Tx) {
    let intent = current_intent(s);
    let Some(l) = s.screen.launcher_mut().filter(|l| l.saved_server.is_some()) else {
        return;
    };
    #[cfg(not(target_arch = "wasm32"))]
    let cancelled_approval = if l.access_request.active() {
        if !l.access_request.cancel_wait() {
            return;
        }
        true
    } else {
        false
    };
    #[cfg(target_arch = "wasm32")]
    let cancelled_approval = false;
    if cancelled_approval || l.project.is_none() {
        cancel_connection(l, &intent);
    }
    if l.project.is_some() || l.pending {
        return;
    }
    let restore = l
        .saved_server
        .as_ref()
        .is_some_and(|selection| selection.expected_server.is_some());
    let switched = activate(l, None);
    l.folder = TextEdit::default();
    l.error = None;
    if switched {
        s.renew_scope();
        s.session_snapshots.clear();
        if let Some(ui) = &mut s.workspace {
            ui.clear_active_selected_server();
        }
    }
    if restore {
        crate::workspace::cancel_saved_server_restore(s);
    }
    meta::sync(s);
    tx.focus("browse", tx.focus_visible());
}

/// Local actions must never fall through to a saved server, even if a switch is blocked.
pub(crate) fn use_home(s: &mut State, tx: &mut Tx) -> bool {
    if s.screen
        .launcher()
        .is_some_and(|l| l.saved_server.is_some())
    {
        back(s, tx);
    }
    s.screen.launcher().is_some_and(|l| {
        l.saved_server.is_none()
            && l.connection.is_some()
            && !l.authentication_required
            && !l.pending
    })
}

fn clear_device_selection(l: &mut Launcher) {
    l.device_tabs.clear_selection();
    remote_sidecars::clear_retry(l);
}

/// Shows one device's tabs, or the default list.
pub(in crate::launcher) fn select_device(s: &mut State, id: Option<&str>, tx: &mut Tx) {
    if let Some(l) = change_source(s, tx) {
        if l.saved_server.is_some() {
            l.device_tabs.selected = id.map(str::to_owned);
        } else {
            device_tabs::show(l, id.map(str::to_owned).into_iter().collect());
        }
    }
}

/// Adds or removes a device's tabs in Recent tabs. One device always stays shown.
pub(in crate::launcher) fn toggle_device(s: &mut State, id: &str, tx: &mut Tx) {
    let Some(l) = s.screen.launcher() else { return };
    if l.saved_server.is_some() {
        // The browsed server's list replaces the checked devices until one is chosen.
        if use_home(s, tx) {
            select_device(s, Some(id), tx);
        }
        return;
    }
    let mut ids = device_tabs::shown(s, l);
    match ids.iter().position(|shown| shown == id) {
        Some(_) if ids.len() == 1 => return,
        Some(index) => _ = ids.remove(index),
        None => ids.push(id.to_owned()),
    }
    if let Some(l) = change_source(s, tx) {
        device_tabs::show(l, ids);
    }
}

fn change_source<'a>(s: &'a mut State, tx: &mut Tx) -> Option<&'a mut Launcher> {
    let intent = current_intent(s);
    let l = s.screen.launcher_mut().filter(|l| l.project.is_none())?;
    // Keep this server as the phone's host, but revoke its pending folder open.
    cancel_connection(l, &intent);
    if l.pending || l.managed_renewal.is_some() {
        return None;
    }
    clear_device_selection(l);
    l.recent_query = Default::default();
    tx.instant();
    Some(l)
}

fn current_intent(s: &State) -> String {
    s.workspace
        .as_ref()
        .map(|ui| ui.active_key().to_string())
        .unwrap_or_else(|| "launcher".into())
}

fn cancel_connection(l: &mut Launcher, intent: &str) {
    if std::mem::take(&mut l.saved_server_connecting) {
        l.openings.revoke_intent(intent);
        l.result = None;
        l.pending = false;
        #[cfg(not(target_arch = "wasm32"))]
        {
            l.access_request = Default::default();
        }
    }
}

pub(crate) fn invalidate_selection(s: &mut State, tx: &mut Tx) -> bool {
    if s.screen
        .launcher()
        .is_some_and(|l| l.saved_server.is_some() && l.project.is_none())
    {
        back(s, tx);
        return s
            .screen
            .launcher()
            .is_some_and(|l| l.saved_server.is_none());
    }
    false
}

pub(in crate::launcher) fn escape(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    event.key == rune::Key::Escape
        && event.mods == rune::Mods::default()
        && invalidate_selection(s, tx)
}
