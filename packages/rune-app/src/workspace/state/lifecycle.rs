use super::{
    Backend, Cache, Project, ProjectScope, State, Tab, TextEdit, Tx, Ui, Workspace, activate,
    capture, drafts, recover_missing_session_draft, same_folder, temporary,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::platform;
use std::collections::HashSet;

impl Ui {
    /// Browser authority belongs to the connected project occurrence, independently of its selection.
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    pub(crate) fn browser_projects<'a>(
        &'a self,
        s: &'a State,
    ) -> impl Iterator<Item = (&'a str, Backend)> + 'a {
        let launcher = s.screen.launcher();
        self.entries
            .iter()
            .enumerate()
            .filter_map(move |(index, entry)| {
                let Tab::Workspace(saved) = &entry.saved else {
                    return None;
                };
                let project = entry.project.as_ref()?;
                let binding = entry.binding.as_ref()?;
                let same_server = launcher.is_some_and(|l| {
                    l.connection.as_ref().is_some_and(|current| {
                        current.base == binding.base
                            && current.client.same_connection(&binding.client)
                    }) || (saved.backend_id.is_none() && l.local_connection())
                });
                if same_server && launcher.is_some_and(|l| l.authentication_required)
                    || !codenomad_client::http::is_loopback_http_url(&binding.base)
                    || (saved.backend_id.is_some() && !binding.client.relayed())
                {
                    return None;
                }
                if index == self.active {
                    let l = launcher?;
                    let current = l.connection.as_ref()?;
                    if l.project.as_ref().map(|p| &p.id) != Some(&project.id)
                        || l.authentication_required
                        || s.stream_offline
                        || !current.client.same_connection(&binding.client)
                        || s.files.as_ref().is_some_and(|files| files.stopped)
                    {
                        return None;
                    }
                } else if self.inactive_tab_hold_state(&entry.key, Some(&project.id))
                    != crate::preview::TabHoldState::Live
                {
                    return None;
                }
                Some((
                    entry.key.as_str(),
                    Backend {
                        workspace: project.id.clone(),
                        session: String::new(),
                        session_directory: None,
                        ..binding.clone()
                    },
                ))
            })
    }

    /// Each open project tab's connection, reachable or not, unless it waits for a new sign-in.
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    pub(crate) fn project_connections(&self) -> impl Iterator<Item = &Backend> {
        self.entries
            .iter()
            .filter(|entry| matches!(entry.saved, Tab::Workspace(_)))
            .filter_map(|entry| entry.binding.as_ref())
            .filter(move |binding| !self.background_watches.auth_expired(binding))
    }

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    pub(crate) fn browser_sessions<'a>(
        &'a self,
        tab: &str,
    ) -> impl Iterator<Item = &'a str> + use<'a> {
        self.entries
            .iter()
            .find(|e| e.key == tab)
            .into_iter()
            .flat_map(|entry| entry.idle_markers.live_sessions())
    }

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    pub(crate) fn inactive_tab_hold_state(
        &self,
        tab_key: &str,
        workspace_id: Option<&str>,
    ) -> crate::preview::TabHoldState {
        let Some(entry) = self.entries.iter().find(|entry| entry.key == tab_key) else {
            return crate::preview::TabHoldState::Closed;
        };
        if let Some(ws_id) = workspace_id {
            let same_project = entry
                .project
                .as_ref()
                .is_some_and(|project| project.id == ws_id)
                || (entry.project.is_none()
                    && entry
                        .binding
                        .as_ref()
                        .is_some_and(|binding| binding.workspace == ws_id));
            if !same_project
                || entry
                    .cache
                    .as_ref()
                    .is_some_and(|cache| cache.workspace_stopped(ws_id))
            {
                return crate::preview::TabHoldState::Closed;
            }
        }
        if entry.cache.as_ref().is_some_and(Cache::is_hold_suspended) {
            return crate::preview::TabHoldState::Suspended;
        }
        crate::preview::TabHoldState::Live
    }

    pub(crate) fn active_workspace(&self) -> Option<(&str, &Workspace)> {
        let entry = self.entries.get(self.active)?;
        let Tab::Workspace(saved) = &entry.saved else {
            return None;
        };
        Some((&entry.key, saved))
    }

    pub(crate) fn active_session(&self) -> Option<&str> {
        match &self.entries[self.active].saved {
            Tab::Workspace(w) => w.active_session_id.as_deref(),
            Tab::Blank | Tab::SideCar(_) => None,
        }
    }

    pub(crate) fn input_ready(&self) -> bool {
        self.ready
    }

    pub(crate) fn schedule_catalogue(&mut self) {
        if cfg!(not(target_arch = "wasm32")) {
            self.entries[self.active].catalogue.schedule(self.clock);
        }
    }

    pub(crate) fn contains_project(&self, id: &str) -> bool {
        self.entries.iter().any(|entry| {
            entry
                .project
                .as_ref()
                .is_some_and(|project| project.id == id)
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn native_window_store(&self) -> Option<platform::storage::Store> {
        self.persistence.store.clone()
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn revoke_cached_sessions(&mut self) {
        for entry in &mut self.entries {
            if let Some(cache) = &mut entry.cache {
                cache.revoke_pairing();
            }
        }
    }

    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    pub(crate) fn profile_policy_changed(
        &mut self,
        policy: platform::storage::windows::RestorePolicy,
    ) {
        if let Some(store) = &self.persistence.store {
            store.refresh_profile_control();
        }
        self.persistence.profile_policy = Some(policy);
    }

    pub(crate) fn waiting_saved_server(&self, s: &State) -> Option<(&str, &str)> {
        let l = s.screen.launcher()?;
        if !self.ready || l.saved_server.is_some() || l.project.is_some() || l.pending {
            return None;
        }
        let active = &self.entries[self.active];
        if active.server_restore_cancelled {
            return None;
        }
        let Tab::Workspace(saved) = &active.saved else {
            return None;
        };
        let id = saved.backend_id.as_deref()?;
        (!matches!(id, "external" | "web")).then_some((id, saved.server_id.as_deref()?))
    }

    pub(crate) fn active_binding(&self) -> Option<&Backend> {
        self.entries
            .get(self.active)
            .and_then(|entry| entry.binding.as_ref())
    }

    pub(crate) fn has_cached_conversation_stream_for(&self, backend: &Backend) -> bool {
        self.entries.iter().any(|entry| {
            entry
                .cache
                .as_ref()
                .is_some_and(Cache::has_conversation_stream)
                && entry
                    .binding
                    .as_ref()
                    .is_some_and(|binding| binding.client.same_connection(&backend.client))
        })
    }

    pub(crate) fn collect_cached_conversation_stream_clients_for(
        &self,
        backend: &Backend,
        clients: &mut Vec<(String, bool)>,
    ) {
        for entry in &self.entries {
            if let Some(cache) = &entry.cache
                && cache.has_conversation_stream()
                && entry
                    .binding
                    .as_ref()
                    .is_some_and(|binding| binding.client.same_connection(&backend.client))
                && let Some(id) = cache.conversation_client_id()
                && !clients.iter().any(|(existing, _)| existing == id)
            {
                clients.push((id.to_owned(), cache.has_healthy_conversation_stream()));
            }
        }
    }
}

pub(crate) fn active_workspace(s: &State) -> Option<(&str, &Workspace)> {
    s.workspace.as_ref()?.active_workspace()
}

pub(crate) fn contains_project(s: &State, id: &str) -> bool {
    s.workspace
        .as_ref()
        .is_some_and(|ui| ui.contains_project(id))
}

pub(crate) fn busy(s: &State) -> bool {
    s.status_permissions.settling()
        || s.transcript_display.messages.pending()
        || s.temporary.in_flight()
        || s.screen.launcher().is_some_and(|l| l.pending)
        || s.workspace.as_ref().is_some_and(|ui| !ui.ready)
}

pub fn input_ready(s: &State) -> bool {
    s.workspace.as_ref().is_none_or(Ui::input_ready)
}

pub fn active_session(s: &State) -> Option<&str> {
    s.workspace.as_ref()?.active_session()
}

pub fn unselect_session(s: &mut State, id: &str) -> bool {
    if active_session(s) != Some(id) {
        return false;
    }
    let stream_deleted = crate::chat::events::drain_outgoing_incoming_deleted(s);
    drafts::settle_outgoing_prompt(s);
    capture(s);
    drafts::drain_window_deleted_sessions(s);
    let was_pending_deleted = {
        let Some(ui) = &mut s.workspace else {
            return false;
        };
        let entry = &mut ui.entries[ui.active];
        let Tab::Workspace(saved) = &mut entry.saved else {
            return false;
        };
        saved.active_session_id = None;
        saved.view.restore_parent_session = None;
        entry.restore_preview = false;
        if entry
            .restore_open_file
            .as_ref()
            .is_some_and(|file| file.session_preview)
        {
            entry.restore_open_file = None;
        }
        let pending = entry.pending_deleted.remove(id) || stream_deleted;
        ui.changed();
        ui.stage_with_stashed(s.temporary.stashed_for_snapshot());
        pending
    };
    if was_pending_deleted {
        recover_missing_session_draft(s, id);
    }
    true
}

pub fn unselect_missing(s: &mut State, id: &str) -> bool {
    if active_session(s) != Some(id) {
        return false;
    }
    capture(s);
    let stashed = s.temporary.stashed_for_snapshot();
    {
        let Some(ui) = &mut s.workspace else {
            return false;
        };
        let entry = &mut ui.entries[ui.active];
        let Tab::Workspace(saved) = &mut entry.saved else {
            return false;
        };
        saved.active_session_id = None;
        saved.view.restore_parent_session = None;
        entry.restore_preview = false;
        if entry
            .restore_open_file
            .as_ref()
            .is_some_and(|file| file.session_preview)
        {
            entry.restore_open_file = None;
        }
        entry.pending_deleted.remove(id);
        ui.changed();
        ui.stage_with_stashed(stashed);
    }
    recover_missing_session_draft(s, id);
    true
}

pub fn prepare_open(s: &mut State, tx: &mut Tx) -> bool {
    if busy(s) {
        return false;
    }
    if s.workspace
        .as_ref()
        .is_some_and(|ui| !matches!(ui.entries[ui.active].saved, Tab::Blank))
    {
        if s.workspace
            .as_ref()
            .is_some_and(|ui| ui.entries.len() >= super::super::MAX_TABS)
        {
            return false;
        }
        let (folder, server) = s
            .screen
            .launcher()
            .map(|l| (l.folder.text.clone(), l.capture_saved_server()))
            .unwrap_or_default();
        super::tabs::append_tab_on_server(s, Tab::Blank, server, tx);
        if let Some(l) = s.screen.launcher_mut() {
            l.folder = TextEdit::new(folder);
        }
    }
    true
}

pub fn connected(s: &mut State) {
    let Some(ui) = &mut s.workspace else {
        return;
    };
    if let Some(l) = s.screen.launcher_mut() {
        l.openings = ui.openings.clone();
    }
    #[cfg(not(target_arch = "wasm32"))]
    let booting = s.screen.launcher().is_some_and(|l| l.booting());
    #[cfg(not(target_arch = "wasm32"))]
    let directory = s
        .screen
        .launcher()
        .and_then(|l| l.state_directory())
        .or_else(|| {
            #[cfg(not(mobile))]
            if s.screen.launcher().is_some_and(|l| l.local_connection()) {
                return platform::window_restore::profile_directory();
            }
            None
        })
        .or_else(platform::storage::configured_directory)
        .or_else(|| {
            let launcher = s.screen.launcher()?;
            if launcher.booting() || launcher.local_connection() {
                return None;
            }
            let base = launcher.connection.as_ref()?.base.as_str();
            platform::storage::standalone_directory(base)
        });
    #[cfg(not(target_arch = "wasm32"))]
    let connected_without_storage = !booting
        && directory.is_none()
        && !platform::storage::suppress_unbacked_warning()
        && s.screen
            .launcher()
            .is_some_and(|l| l.connection.is_some() && !l.has_owned_server());
    #[cfg(target_arch = "wasm32")]
    let directory = None;
    ui.persistence
        .start(directory, &s.documents, s.wake.clone());
    #[cfg(not(target_arch = "wasm32"))]
    if connected_without_storage {
        ui.persistence.mark_unbacked(&s.documents);
    }
    if ui.persistence.loading {
        ui.ready = false;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if booting && !ui.persistence.loading && ui.persistence.store.is_none() {
        ui.ready = false;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if !booting && !ui.persistence.loading {
        ui.ready = true;
    }
}

#[cfg(all(test, not(any(target_arch = "wasm32", mobile))))]
pub(crate) fn profile_policy_changed(
    s: &mut State,
    policy: platform::storage::windows::RestorePolicy,
) {
    if let Some(ui) = s.workspace.as_mut() {
        ui.profile_policy_changed(policy);
    }
}

fn same_renew_server(backend: &Backend, current: &Backend, browsing: bool) -> bool {
    backend.base == current.base
        && backend.client.server_identity().is_some()
        && backend.client.server_identity() == current.client.server_identity()
        && !(browsing && backend.client.same_relay_generation(&current.client))
}

pub(crate) fn unbind_pictures_for_connection(
    s: &mut State,
    client: &codenomad_client::http::Http,
) -> bool {
    let matches = |bound: &Backend| bound.client.same_connection(client);
    let mut unbound = s.transcript_display.pictures.unbind_if(matches);
    if let Some(ui) = &mut s.workspace {
        for entry in &mut ui.entries {
            if let Some(cache) = entry.cache.as_mut() {
                unbound |= cache.pictures_mut().unbind_if(matches);
            }
        }
    }
    if let Some(stashed) = s.temporary.stashed_for_snapshot_mut()
        && let Some(cache) = stashed.entry.cache.as_mut()
    {
        unbound |= cache.pictures_mut().unbind_if(matches);
    }
    unbound
}

pub(crate) fn renew_connection(s: &mut State) {
    let Some(launcher) = s.screen.launcher() else {
        return;
    };
    let Some(current) = &launcher.connection else {
        return;
    };
    let browsing = launcher.project.is_none();
    let renew = |backend: &mut Backend| {
        if !same_renew_server(backend, current, browsing) {
            return false;
        }
        backend.client = current.client.clone();
        backend.client_id.clone_from(&current.client_id);
        true
    };
    let replaced = |bound: &Backend| {
        same_renew_server(bound, current, browsing)
            && !bound.client.same_connection(&current.client)
    };
    if let Some(ui) = &mut s.workspace {
        let stashed = s
            .temporary
            .stashed_for_snapshot_mut()
            .filter(|_| current.client.relayed())
            .map(|stashed| {
                renew(&mut stashed.backend);
                &mut stashed.entry
            });
        for (index, item) in ui.entries.iter_mut().chain(stashed).enumerate() {
            if !item.binding.as_mut().is_some_and(renew) {
                continue;
            }
            // Activation restores the launcher's connection from the tab's selection.
            if current.client.relayed() {
                item.selected_server = launcher.capture_saved_server();
            }
            if index != ui.active
                && let Some(cache) = item.cache.as_mut()
            {
                cache
                    .pictures_mut()
                    .unbind_if(|bound| !bound.client.same_connection(&current.client));
                if let Tab::Workspace(w) = &item.saved
                    && let Some(id) = &w.active_session_id
                {
                    item.rebind_after_send = Some(id.clone());
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        if current.client.relayed()
            && let Some(store) = &ui.persistence.store
        {
            // A new relay generation can arrive without a snapshot revision.
            store.renew_departures(|backend| {
                renew(backend);
            });
        }
    }
    s.transcript_display.pictures.unbind_if(replaced);
    if let Some(stashed) = s.temporary.stashed_for_snapshot_mut()
        && let Some(cache) = stashed.entry.cache.as_mut()
    {
        cache.pictures_mut().unbind_if(replaced);
    }
}

pub fn resume(s: &mut State, tx: &mut Tx) {
    if s.screen.launcher().is_some_and(|l| {
        l.project.is_none() && l.server_id.is_none() && (l.pending || l.error.is_some())
    }) {
        return;
    }
    if s.workspace.as_ref().is_some_and(|ui| {
        ui.ready
            && (ui.entries[ui.active].project.is_none() || ui.entries[ui.active].background_only)
    }) {
        activate(s, tx);
    }
}

pub(crate) fn cancel_saved_server_restore(s: &mut State) {
    if let Some(ui) = &mut s.workspace {
        ui.entries[ui.active].server_restore_cancelled = true;
    }
}

pub(crate) fn resume_saved_server(s: &mut State) {
    let Some(ui) = s.workspace.as_mut() else {
        return;
    };
    let Some(l) = s.screen.launcher() else { return };
    let item = &mut ui.entries[ui.active];
    item.selected_server = l.capture_saved_server();
    if l.project.is_none()
        && item.project.is_none()
        && let Tab::Workspace(saved) = &item.saved
        && saved.backend_id.as_deref()
            == l.saved_server
                .as_ref()
                .map(|selected| selected.profile.id.as_str())
    {
        let saved = saved.clone();
        crate::workspace::hooks::launcher_restore(s, saved);
    }
}

pub fn retry(s: &mut State, tx: &mut Tx) {
    if let Some(ui) = &mut s.workspace {
        ui.entries[ui.active].server_restore_cancelled = false;
        ui.persistence.retry();
        ui.persistence.retry_file_drafts(s.wake.clone());
    }
    tx.wake_after(std::time::Duration::ZERO);
    connected(s);
    resume(s, tx);
}

pub fn opened(s: &mut State, project: &Project) {
    let recent_name = (!project.temporary)
        .then(|| {
            s.screen
                .launcher()
                .and_then(|l| l.device_folder_name(s, &project.path))
        })
        .flatten();
    let temporary_base_name = s.workspace_hooks.temporary_base_name;
    let (Some(ui), Some(l)) = (&mut s.workspace, s.screen.launcher()) else {
        return;
    };
    let (backend_id, _) = l.backend_scope();
    let occurrence = (0..super::super::MAX_TABS as u64).find(|ordinal| !ui.entries.iter().any(|entry| {
        matches!(&entry.saved, Tab::Workspace(w) if same_folder(&w.folder, &project.path) && w.backend_id == backend_id && (backend_id.is_none() || w.server_id == l.server_id) && w.occurrence == *ordinal)
    })).unwrap_or(0);
    let inherited_name = ui
        .entries
        .iter()
        .find_map(|entry| match &entry.saved {
            Tab::Workspace(w)
                if same_folder(&w.folder, &project.path)
                    && w.backend_id == backend_id
                    && (backend_id.is_none() || w.server_id == l.server_id) =>
            {
                w.project_name.clone()
            }
            _ => None,
        })
        .or_else(|| {
            ui.closed.iter().rev().find_map(|w| {
                (same_folder(&w.folder, &project.path)
                    && w.backend_id == backend_id
                    && (backend_id.is_none() || w.server_id == l.server_id))
                    .then(|| w.project_name.clone())
                    .flatten()
            })
        });
    let initial_name = recent_name
        .map_or(inherited_name, |name| {
            Workspace::sanitize_project_name(&name)
        })
        .or_else(|| {
            if project.temporary {
                let base = temporary_base_name();
                Some(temporary::next_temporary_name(ui, &base))
            } else {
                None
            }
        });
    let item = &mut ui.entries[ui.active];
    if matches!(&item.saved, Tab::Workspace(w) if same_folder(&w.folder, &project.path) && w.backend_id == backend_id && (backend_id.is_none() || w.server_id == l.server_id))
    {
        if !super::idle_markers::same_server_attachment(
            item.binding.as_ref(),
            l.connection.as_ref(),
            item.project.as_ref().map(|p| p.id.as_str()),
            &project.id,
        ) {
            item.idle_markers.clear();
            item.invalidate_owned_directories();
        }
        if let Tab::Workspace(w) = &mut item.saved {
            w.workspace_id = Some(project.id.clone());
            w.temporary = project.temporary;
            if w.temporary && w.project_name.is_none() {
                w.project_name = initial_name;
            }
        }
    } else {
        let reopen_scope = ProjectScope {
            backend_id: backend_id.clone(),
            server_id: if backend_id.is_some() {
                l.server_id.clone()
            } else {
                None
            },
            folder: project.path.clone(),
        };
        let closed_keys: std::collections::BTreeSet<String> = ui
            .closed
            .iter()
            .filter(|w| reopen_scope.matches(w))
            .flat_map(|w| {
                w.drafts
                    .keys()
                    .chain(w.attachment_drafts.iter())
                    .chain(w.attachment_parts.keys())
            })
            .cloned()
            .collect();
        let pending_keys: HashSet<String> = closed_keys.iter().cloned().collect();
        let reopened_workspace = Workspace {
            backend_id: backend_id.clone(),
            server_id: if backend_id.is_some() {
                l.server_id.clone()
            } else {
                None
            },
            folder: project.path.clone(),
            project_name: initial_name,
            temporary: project.temporary,
            occurrence,
            workspace_id: Some(project.id.clone()),
            active_session_id: None,
            drafts: std::collections::BTreeMap::new(),
            attachment_drafts: std::collections::BTreeSet::new(),
            attachment_parts: std::collections::BTreeMap::new(),
            view: Default::default(),
        };
        let pending_deleted: Vec<String> = ui
            .closed_pending_deleted
            .iter()
            .filter_map(|(scope, id)| scope.matches(&reopened_workspace).then(|| id.clone()))
            .collect();
        let item = &mut ui.entries[ui.active];
        item.blank_cleanup.clear();
        item.idle_markers.clear();
        item.cleared.clear();
        item.pending_drafts = pending_keys;
        item.restored_drafts.clear();
        item.derived_from.clear();
        item.clear_authority.clear();
        item.superseded_on_delete.clear();
        item.pending_deleted.extend(pending_deleted);
        item.saved = Tab::Workspace(reopened_workspace);
        item.live_drafts.clear();
        for id in &closed_keys {
            drafts::sync_pending_closed_projections(ui, &reopen_scope, id);
        }
        ui.sidecar_activation = None;
    }
    let item = &mut ui.entries[ui.active];
    item.selected_server = l.capture_saved_server();
    item.project = Some(project.clone());
    item.binding = l.connection.clone();
    item.background_only = false;
    item.catalogue.schedule(ui.clock);
    ui.changed();
    // A folder opened again in place keeps what is open over it.
    if s.surface_moved() {
        s.command_palette.dismiss();
        s.tab_rename.dismiss();
    }
}

pub(crate) fn clear_failed_background_restore(s: &mut State) {
    let release = s.workspace.as_mut().and_then(|ui| {
        let item = ui.entries.get_mut(ui.active)?;
        if !item.background_only {
            return None;
        }
        item.background_only = false;
        item.idle_markers.clear();
        let project = item.project.take();
        let binding = item.binding.take();
        binding.zip(project)
    });
    if let Some((backend, project)) = release {
        crate::workspace::hooks::abort_blank_cleanup_for_project(s, &project.id);
        crate::platform::spawn(async move {
            let _ = backend.release_project(&project.id).await;
        });
    }
}

pub fn schedule_catalogue(s: &mut State) {
    if let Some(ui) = &mut s.workspace {
        ui.schedule_catalogue();
    }
}

pub fn schedule_catalogue_refresh(s: &mut State) {
    if let Some(ui) = &mut s.workspace {
        ui.entries[ui.active].catalogue.schedule_urgent(ui.clock);
    }
    #[cfg(target_arch = "wasm32")]
    if let Some(l) = s.screen.launcher_mut() {
        l.linked.mark_reload();
    }
}

#[cfg(test)]
pub fn has_conversation_stream(s: &State) -> bool {
    s.incoming
        .as_ref()
        .is_some_and(|incoming| !incoming.is_closed())
        || s.workspace.as_ref().is_some_and(|ui| {
            ui.entries.iter().any(|entry| {
                entry
                    .cache
                    .as_ref()
                    .is_some_and(Cache::has_conversation_stream)
            })
        })
}

#[cfg(test)]
pub fn conversation_stream_clients(s: &State) -> Vec<(String, bool)> {
    let mut clients = Vec::new();
    if s.incoming
        .as_ref()
        .is_some_and(|incoming| !incoming.is_closed())
        && let Some(id) = &s.conversation_client_id
    {
        clients.push((id.clone(), s.conversation_stream_connected));
    }
    if let Some(ui) = &s.workspace {
        for entry in &ui.entries {
            if let Some(cache) = &entry.cache
                && cache.has_conversation_stream()
                && let Some(id) = cache.conversation_client_id()
                && !clients.iter().any(|(existing, _)| existing == id)
            {
                clients.push((id.to_owned(), cache.has_healthy_conversation_stream()));
            }
        }
    }
    clients
}
