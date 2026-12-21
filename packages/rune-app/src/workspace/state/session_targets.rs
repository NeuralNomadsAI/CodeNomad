//! Safe, read-only enumeration and revalidated navigation to loaded sessions
//! across authorized open project tabs in this window.
use super::{
    Backend, Entry, Project, Session, State, Tab, Tx, Ui, Workspace, active_session,
    auto_cleanup_is_deleting_session, busy,
    catalogue::families::{exact_key, path_within_or_equal},
    close_mission_reader,
    idle_markers::same_host_binding,
    mission_confirmation, mission_delete_open, same_folder, strip, tabs,
};
use codenomad_client::settings::servers::{RemoteServerProfile, display_name, same_destination};
use std::collections::HashSet;
use std::ops::ControlFlow;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SessionTarget {
    tab_key: String,
    occurrence: u64,
    workspace_id: String,
    folder: String,
    backend_id: Option<String>,
    backend_url: String,
    server_id: Option<String>,
    session_id: String,
}

impl SessionTarget {
    pub(crate) fn tab_key(&self) -> &str {
        &self.tab_key
    }

    pub(crate) fn session_id(&self) -> &str {
        &self.session_id
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct LoadedSessionCandidate<'a> {
    pub(crate) session_id: &'a str,
    pub(crate) title: &'a str,
    pub(crate) project_label: &'a str,
    pub(crate) server_label: Option<&'a str>,
    pub(crate) can_open: bool,
    tab_key: &'a str,
    occurrence: u64,
    workspace_id: &'a str,
    folder: &'a str,
    backend_id: Option<&'a str>,
    backend_url: &'a str,
    server_id: Option<&'a str>,
}

impl LoadedSessionCandidate<'_> {
    pub(crate) fn target(&self) -> SessionTarget {
        SessionTarget {
            tab_key: self.tab_key.to_owned(),
            occurrence: self.occurrence,
            workspace_id: self.workspace_id.to_owned(),
            folder: self.folder.to_owned(),
            backend_id: self.backend_id.map(str::to_owned),
            backend_url: self.backend_url.to_owned(),
            server_id: self.server_id.map(str::to_owned),
            session_id: self.session_id.to_owned(),
        }
    }
}

struct AuthorizedTab<'a> {
    index: usize,
    entry: &'a Entry,
    saved: &'a Workspace,
    project: &'a Project,
    backend: &'a Backend,
    is_active: bool,
    sessions: &'a [Session],
    linked_rows: &'a [Session],
    active_session_id: Option<&'a str>,
    active_chat_title: Option<&'a str>,
    server_id: Option<&'a str>,
    selected_server: Option<&'a super::super::saved_server::Selection>,
    project_root: Option<(bool, String)>,
    owned_directories: Option<&'a HashSet<(bool, String)>>,
    nested_open_tabs: Vec<(bool, String)>,
}

fn is_saved_server_profile(saved: &Workspace) -> bool {
    saved
        .backend_id
        .as_deref()
        .is_some_and(|id| !matches!(id, "web" | "external"))
}

fn is_navigable_session_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with("ses_cn_schedule_")
        && !crate::workspace::is_local_draft_id(id)
        && codenomad_client::history::valid_id(id)
}

fn global_auth_blocked(s: &State) -> bool {
    if crate::platform::pairing::required(s) {
        return true;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if crate::chat::authentication::open(s) {
        return true;
    }
    false
}

fn confirmation_blocked(s: &State) -> bool {
    global_auth_blocked(s)
        || s.files
            .as_ref()
            .is_some_and(|files| files.document.confirmation().is_some())
        || crate::git::modal_open(s)
        || crate::panel_scripts::worktree_confirmation_open(s)
        || mission_confirmation(s).is_some()
        || mission_delete_open(s)
}

fn same_tab_busy(s: &State) -> bool {
    s.status_permissions.settling()
        || s.transcript_display.messages.pending()
        || s.temporary.in_flight()
        || s.workspace.as_ref().is_some_and(|ui| !ui.ready)
}

fn is_deleting_session(s: &State, entry: &Entry, project_id: &str, session_id: &str) -> bool {
    entry.pending_deleted.contains(session_id)
        || s.blank_cleanup.is_deleting_session(project_id, session_id)
        || auto_cleanup_is_deleting_session(s, project_id, session_id)
}

fn authorized_tab<'a>(ui: &'a Ui, index: usize, s: &'a State) -> Option<AuthorizedTab<'a>> {
    if !ui.ready || global_auth_blocked(s) {
        return None;
    }
    let entry = ui.entries.get(index)?;
    if entry.closing_deferred {
        return None;
    }
    let Tab::Workspace(saved) = &entry.saved else {
        return None;
    };
    if saved.folder.is_empty() {
        return None;
    }
    let is_active = index == ui.active;
    let launcher = s.screen.launcher()?;
    if strip::entry_stopped(entry, is_active, s) {
        return None;
    }
    let is_saved_server = is_saved_server_profile(saved);
    if is_saved_server {
        if entry.server_restore_cancelled || !crate::settings::multi_backend(s) {
            return None;
        }
        if crate::launcher::saved_server::host_version_meta(launcher)
            .is_some_and(|meta| !meta.allows_servers())
        {
            return None;
        }
    }

    let (
        project,
        backend,
        sessions,
        linked_rows,
        active_session_id,
        active_chat_title,
        selected_server,
    ) = if is_active {
        if launcher.authentication_required
            || launcher.password_required
            || !launcher.matches_saved_backend(saved)
        {
            return None;
        }
        let project = launcher.project.as_ref()?;
        if entry.project.as_ref().is_some_and(|p| p.id != project.id)
            || saved
                .workspace_id
                .as_deref()
                .is_some_and(|id| id != project.id)
            || !same_folder(&saved.folder, &project.path)
        {
            return None;
        }
        let conn = launcher.connection.as_ref()?;
        if conn.client.attestation_revoked() || conn.client.server_identity_mismatch() {
            return None;
        }
        if let Some(binding) = entry.binding.as_ref()
            && !same_host_binding(binding, conn)
        {
            return None;
        }
        if is_saved_server {
            let selected = launcher.saved_server.as_ref()?;
            if !conn.client.relayed()
                || saved.backend_id.as_deref() != Some(selected.profile.id.as_str())
                || saved.server_id.is_none()
                || conn.client.server_identity() != saved.server_id.as_deref()
            {
                return None;
            }
            if let Some(host) = crate::launcher::saved_server::host(launcher)
                && (host.client.attestation_revoked()
                    || host.client.server_identity_mismatch()
                    || conn.host_base() != host.base)
            {
                return None;
            }
        } else {
            if conn.client.relayed() || launcher.saved_server.is_some() {
                return None;
            }
            if let (Some(expected), Some(actual)) =
                (saved.server_id.as_deref(), conn.client.server_identity())
                && actual != expected
            {
                return None;
            }
        }
        let in_chat = !s.screen.is_launcher() && s.phase != crate::Phase::Failed;
        let active_sid = in_chat
            .then_some(saved.active_session_id.as_deref())
            .flatten();
        let chat_title = in_chat
            .then_some(s.chat_title.as_str())
            .filter(|title| !title.trim().is_empty());
        (
            project,
            conn,
            launcher.sessions.as_slice(),
            launcher.linked.rows.as_slice(),
            active_sid,
            chat_title,
            launcher.saved_server.as_ref(),
        )
    } else {
        if entry.background_only {
            return None;
        }
        let cache = entry.cache.as_ref()?;
        let project = entry.project.as_ref()?;
        if saved
            .workspace_id
            .as_deref()
            .is_some_and(|id| id != project.id)
            || !same_folder(&saved.folder, &project.path)
        {
            return None;
        }
        let binding = entry.binding.as_ref()?;
        if binding.client.attestation_revoked() || binding.client.server_identity_mismatch() {
            return None;
        }
        let launcher_auth_blocked = launcher.authentication_required || launcher.password_required;
        if launcher_auth_blocked && strip::matches_launcher_host(entry, s) {
            return None;
        }
        if is_saved_server {
            let selected = entry.selected_server.as_ref()?;
            if !binding.client.relayed()
                || saved.backend_id.as_deref() != Some(selected.profile.id.as_str())
                || saved.server_id.is_none()
                || binding.client.server_identity() != saved.server_id.as_deref()
            {
                return None;
            }
            if launcher.saved_server.is_none()
                && launcher_auth_blocked
                && launcher
                    .connection
                    .as_ref()
                    .is_some_and(|conn| binding.host_base() == conn.base)
            {
                return None;
            }
            let reusable_active = launcher
                .saved_server
                .as_ref()
                .is_some_and(|current| same_destination(&current.profile, &selected.profile))
                && !launcher_auth_blocked
                && launcher
                    .connection
                    .as_ref()
                    .is_some_and(|conn| same_host_binding(binding, conn));
            let has_captured_conn = selected.connection.as_ref().is_some_and(|conn| {
                Some(conn.server.as_str()) == saved.server_id.as_deref()
                    && same_host_binding(binding, &conn.backend)
            });
            if !reusable_active && !has_captured_conn {
                return None;
            }
            if let Some(host) = crate::launcher::saved_server::host(launcher)
                && (host.client.attestation_revoked()
                    || host.client.server_identity_mismatch()
                    || binding.host_base() != host.base)
            {
                return None;
            }
        } else {
            if binding.client.relayed() || entry.selected_server.is_some() {
                return None;
            }
            if launcher.saved_server.is_none() && launcher_auth_blocked {
                return None;
            }
            let home = crate::launcher::saved_server::host(launcher)?;
            if !same_host_binding(binding, home) {
                return None;
            }
            if let (Some(expected), Some(actual)) =
                (saved.server_id.as_deref(), binding.client.server_identity())
                && actual != expected
            {
                return None;
            }
            if saved.backend_id.is_some()
                && (saved.server_id.is_none()
                    || saved.server_id.as_deref()
                        != crate::launcher::saved_server::host_server_id(launcher))
            {
                return None;
            }
        }
        let in_chat = !cache.is_launcher_visible();
        let active_sid = in_chat
            .then_some(saved.active_session_id.as_deref())
            .flatten();
        let chat_title = in_chat
            .then_some(cache.title())
            .filter(|title| !title.trim().is_empty());
        (
            project,
            binding,
            entry.sessions.as_slice(),
            entry.linked.rows.as_slice(),
            active_sid,
            chat_title,
            entry.selected_server.as_ref(),
        )
    };

    let server_id = backend
        .client
        .server_identity()
        .or(saved.server_id.as_deref());
    let project_root = entry.project_root().and_then(exact_key);
    let owned_directories = entry.current_owned_directories();
    let nested_open_tabs = strip::nested_open_tab_directories(
        &ui.entries,
        index,
        project_root.as_ref(),
        owned_directories,
    );

    Some(AuthorizedTab {
        index,
        entry,
        saved,
        project,
        backend,
        is_active,
        sessions,
        linked_rows,
        active_session_id,
        active_chat_title,
        server_id,
        selected_server,
        project_root,
        owned_directories,
        nested_open_tabs,
    })
}

impl AuthorizedTab<'_> {
    fn matches_target(&self, target: &SessionTarget) -> bool {
        self.entry.key == target.tab_key
            && self.saved.occurrence == target.occurrence
            && self.project.id == target.workspace_id
            && same_folder(&self.saved.folder, &target.folder)
            && self.saved.backend_id == target.backend_id
            && self.backend.base == target.backend_url
            && self.server_id == target.server_id.as_deref()
    }

    fn session_directory_key(&self, session_id: &str) -> Option<(bool, String)> {
        self.backend
            .cached_session_directory(self.project, session_id)
            .as_deref()
            .and_then(exact_key)
            .or_else(|| {
                self.entry
                    .idle_markers
                    .session_directory(session_id)
                    .and_then(exact_key)
            })
    }

    fn dir_in_nested_tab(&self, dir: &(bool, String)) -> bool {
        self.nested_open_tabs
            .iter()
            .any(|nested| path_within_or_equal(dir, nested))
    }

    fn dir_matches_exact(&self, dir: &(bool, String)) -> bool {
        self.project_root.as_ref() == Some(dir)
            || self
                .owned_directories
                .is_some_and(|owned| owned.contains(dir))
    }

    fn dir_is_served(&self, dir: &(bool, String)) -> bool {
        self.project_root
            .as_ref()
            .is_some_and(|root| path_within_or_equal(dir, root))
            || self
                .owned_directories
                .is_some_and(|owned| owned.iter().any(|root| path_within_or_equal(dir, root)))
    }

    fn has_owned_unarchived_descendant(&self, s: &State, parent_id: &str) -> bool {
        if !self.backend.has_session_children(self.project, parent_id) {
            return false;
        }
        let mut stack: Vec<(String, usize)> = vec![(parent_id.to_owned(), 0)];
        let mut visited = HashSet::new();
        visited.insert(parent_id.to_owned());
        while let Some((cur, depth)) = stack.pop() {
            if depth >= crate::launcher::Launcher::MAX_TREE_DEPTH
                || !self.backend.has_session_children(self.project, &cur)
            {
                continue;
            }
            for child in self.backend.session_children(self.project, &cur) {
                if !is_navigable_session_id(&child.id)
                    || child.parent_id.starts_with("ses_cn_schedule_")
                    || !visited.insert(child.id.clone())
                    || is_deleting_session(s, self.entry, &self.project.id, &child.id)
                    || self.backend.is_session_archived(self.project, &child.id)
                {
                    continue;
                }
                if let Some(dir) = self.session_directory_key(&child.id) {
                    if !self.dir_in_nested_tab(&dir) && self.dir_matches_exact(&dir) {
                        return true;
                    }
                }
                stack.push((child.id, depth + 1));
            }
        }
        false
    }

    fn root_placed(&self, s: &State, session_id: &str) -> bool {
        let Some(dir) = self.session_directory_key(session_id) else {
            return true;
        };
        if self.dir_in_nested_tab(&dir) {
            return false;
        }
        if self.owned_directories.is_none() {
            return true;
        }
        self.dir_matches_exact(&dir) || self.has_owned_unarchived_descendant(s, session_id)
    }

    fn child_placed(&self, session_id: &str) -> bool {
        let Some(dir) = self.session_directory_key(session_id) else {
            return true;
        };
        if self.dir_in_nested_tab(&dir) {
            return false;
        }
        if self.owned_directories.is_none() {
            return true;
        }
        self.dir_is_served(&dir)
    }

    fn ancestor_blocked(&self, session_id: &str) -> bool {
        let mut cur = session_id.to_owned();
        let mut seen = HashSet::new();
        seen.insert(cur.clone());
        for _ in 0..crate::launcher::Launcher::MAX_TREE_DEPTH {
            let parent = self
                .backend
                .session_parent_id(self.project, &cur)
                .or_else(|| self.entry.idle_markers.parent_id(&cur).map(str::to_owned));
            let Some(parent_id) = parent else {
                return false;
            };
            if !is_navigable_session_id(&parent_id)
                || self.backend.is_session_archived(self.project, &parent_id)
            {
                return true;
            }
            if !seen.insert(parent_id.clone()) {
                return false;
            }
            cur = parent_id;
        }
        false
    }

    fn can_open_session(&self, ui: &Ui, s: &State, session_id: &str) -> bool {
        if confirmation_blocked(s) {
            return false;
        }
        let already_active = self.active_session_id == Some(session_id);
        if self.is_active {
            if same_tab_busy(s) {
                return false;
            }
            let Some(launcher) = s.screen.launcher() else {
                return false;
            };
            if !launcher.can_select_session() {
                return false;
            }
            already_active || ui.entry_can_change_session(self.index, s)
        } else {
            if busy(s) {
                return false;
            }
            if self
                .entry
                .cache
                .as_ref()
                .is_some_and(super::Cache::has_file_confirmation)
            {
                return false;
            }
            already_active || ui.entry_can_change_session(self.index, s)
        }
    }

    fn server_label(&self, profiles: Option<&[RemoteServerProfile]>) -> Option<String> {
        let selected = self.selected_server?;
        let profiles = profiles?;
        let label = profiles
            .iter()
            .find(|profile| same_destination(profile, &selected.profile))
            .map(|current| display_name(current, profiles))
            .unwrap_or_else(|| display_name(&selected.profile, profiles));
        let trimmed = label.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    }

    fn walk_admitted_sessions(
        &self,
        s: &State,
        mut on_session: impl FnMut(&str, &str) -> ControlFlow<()>,
    ) {
        let mut seen_roots: HashSet<&str> = HashSet::new();
        let mut seen_children: HashSet<String> = HashSet::new();
        for row in self.sessions.iter().chain(self.linked_rows.iter()) {
            let id = row.id.as_str();
            if !is_navigable_session_id(id) || !seen_roots.insert(id) {
                continue;
            }
            if is_deleting_session(s, self.entry, &self.project.id, id)
                || self.backend.is_session_archived(self.project, id)
            {
                continue;
            }
            if self.root_placed(s, id) && on_session(id, &row.title).is_break() {
                return;
            }
            if self.backend.has_session_children(self.project, id) {
                let mut stack: Vec<(String, usize)> = vec![(id.to_owned(), 0)];
                while let Some((parent_id, depth)) = stack.pop() {
                    if depth >= crate::launcher::Launcher::MAX_TREE_DEPTH
                        || !self.backend.has_session_children(self.project, &parent_id)
                    {
                        continue;
                    }
                    for child in self.backend.session_children(self.project, &parent_id) {
                        if !is_navigable_session_id(&child.id)
                            || child.parent_id.starts_with("ses_cn_schedule_")
                            || seen_roots.contains(child.id.as_str())
                            || !seen_children.insert(child.id.clone())
                            || is_deleting_session(s, self.entry, &self.project.id, &child.id)
                            || self.backend.is_session_archived(self.project, &child.id)
                        {
                            continue;
                        }
                        if self.child_placed(&child.id)
                            && on_session(&child.id, &child.title).is_break()
                        {
                            return;
                        }
                        stack.push((child.id, depth + 1));
                    }
                }
            }
        }

        if let Some(active_id) = self.active_session_id
            && is_navigable_session_id(active_id)
            && !seen_roots.contains(active_id)
            && !seen_children.contains(active_id)
            && self
                .entry
                .binding
                .as_ref()
                .is_none_or(|binding| binding.session.is_empty() || binding.session == active_id)
            && !is_deleting_session(s, self.entry, &self.project.id, active_id)
            && !self.backend.is_session_archived(self.project, active_id)
            && !self.ancestor_blocked(active_id)
        {
            let is_child = self
                .backend
                .session_parent_id(self.project, active_id)
                .is_some()
                || self.entry.idle_markers.parent_id(active_id).is_some();
            let placed = if is_child {
                self.child_placed(active_id)
            } else {
                self.root_placed(s, active_id)
            };
            if placed {
                let _ = on_session(active_id, self.active_chat_title.unwrap_or(""));
            }
        }
    }

    fn visit_sessions(
        &self,
        ui: &Ui,
        s: &State,
        project_label: &str,
        server_label: Option<&str>,
        visit: &mut impl FnMut(LoadedSessionCandidate<'_>),
    ) {
        self.walk_admitted_sessions(s, |session_id, title| {
            let effective_title = if title.trim().is_empty()
                && self.active_session_id == Some(session_id)
                && let Some(chat_title) = self.active_chat_title
            {
                chat_title
            } else {
                title
            };
            visit(LoadedSessionCandidate {
                session_id,
                title: effective_title,
                project_label,
                server_label,
                can_open: self.can_open_session(ui, s, session_id),
                tab_key: &self.entry.key,
                occurrence: self.saved.occurrence,
                workspace_id: &self.project.id,
                folder: &self.saved.folder,
                backend_id: self.saved.backend_id.as_deref(),
                backend_url: &self.backend.base,
                server_id: self.server_id,
            });
            ControlFlow::Continue(())
        });
    }

    fn admits_session(&self, s: &State, target_id: &str) -> bool {
        if !is_navigable_session_id(target_id)
            || is_deleting_session(s, self.entry, &self.project.id, target_id)
            || self.backend.is_session_archived(self.project, target_id)
        {
            return false;
        }
        let mut found = false;
        self.walk_admitted_sessions(s, |session_id, _| {
            if session_id == target_id {
                found = true;
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        });
        found
    }
}

fn disambiguated_labels(
    tabs: &[AuthorizedTab<'_>],
    temporary_base_name: fn() -> String,
    profiles: Option<&[RemoteServerProfile]>,
) -> Vec<(String, Option<String>)> {
    let base: Vec<(String, Option<String>)> = tabs
        .iter()
        .map(|tab| {
            (
                strip::project_title(tab.entry, tab.saved, temporary_base_name),
                tab.server_label(profiles),
            )
        })
        .collect();
    tabs.iter()
        .enumerate()
        .map(|(i, tab)| {
            let (ref title, ref server) = base[i];
            let has_duplicate_title =
                base.iter()
                    .enumerate()
                    .any(|(j, (other_title, other_server))| {
                        j != i && other_title == title && other_server == server
                    });
            if !has_duplicate_title {
                return (title.clone(), server.clone());
            }
            let has_same_folder_peer = tabs.iter().enumerate().any(|(j, other)| {
                j != i
                    && base[j].0 == *title
                    && base[j].1 == *server
                    && same_folder(&other.saved.folder, &tab.saved.folder)
            });
            let label = if has_same_folder_peer {
                format!("{title} #{}", tab.saved.occurrence + 1)
            } else {
                format!("{title} · {}", tab.saved.folder)
            };
            (label, server.clone())
        })
        .collect()
}

/// Visits already-loaded, unarchived, authorized sessions across open project tabs
/// in this window (active tab first, then strip order) without cloning session lists
/// or issuing network reads.
pub(crate) fn visit_loaded_session_targets(
    s: &State,
    mut visit: impl FnMut(LoadedSessionCandidate<'_>),
) {
    let Some(ui) = s.workspace.as_ref() else {
        return;
    };
    if !ui.ready || global_auth_blocked(s) {
        return;
    }
    let mut tabs = Vec::with_capacity(ui.entries.len());
    if let Some(active) = authorized_tab(ui, ui.active, s) {
        tabs.push(active);
    }
    for index in 0..ui.entries.len() {
        if index != ui.active
            && let Some(tab) = authorized_tab(ui, index, s)
        {
            tabs.push(tab);
        }
    }
    if tabs.is_empty() {
        return;
    }
    let profiles = tabs
        .iter()
        .any(|tab| tab.selected_server.is_some())
        .then(|| crate::settings::remote_servers_snapshot(s));
    let labels = disambiguated_labels(
        &tabs,
        s.workspace_hooks.temporary_base_name,
        profiles.as_deref(),
    );
    for (tab, (project_label, server_label)) in tabs.iter().zip(&labels) {
        tab.visit_sessions(ui, s, project_label, server_label.as_deref(), &mut visit);
    }
}

fn find_admitted_target<'a>(
    ui: &'a Ui,
    s: &'a State,
    target: &SessionTarget,
) -> Option<AuthorizedTab<'a>> {
    let index = ui
        .entries
        .iter()
        .position(|entry| entry.key == target.tab_key)?;
    let tab = authorized_tab(ui, index, s)?;
    (tab.matches_target(target)
        && tab.admits_session(s, &target.session_id)
        && tab.can_open_session(ui, s, &target.session_id))
    .then_some(tab)
}

#[cfg(test)]
pub(super) fn can_open_session_target(s: &State, target: &SessionTarget) -> bool {
    s.workspace
        .as_ref()
        .is_some_and(|ui| find_admitted_target(ui, s, target).is_some())
}

fn reveal_active_session_safely(s: &mut State, tx: &mut Tx) {
    crate::git::close_preview(s);
    if let Some(files) = &mut s.files
        && files.has_preview()
        && !files.document.has_unsaved_edits()
        && files.document.confirmation().is_none()
    {
        files.close_reader();
    }
    close_mission_reader(s);
    crate::preview::show_chat(s, tx);
    crate::chat::reading::restore_position(s, tx);
    tx.instant();
}

/// Revalidates `target` at activation time and navigates through the existing tab and
/// session selection paths while preserving drafts, unsaved files, and open confirmations.
pub(crate) fn open_session_target(s: &mut State, target: &SessionTarget, tx: &mut Tx) -> bool {
    if confirmation_blocked(s) || super::super::hooks::modal_open(s) {
        return false;
    }
    let Some(is_active_tab) = s
        .workspace
        .as_ref()
        .and_then(|ui| find_admitted_target(ui, s, target).map(|tab| tab.is_active))
    else {
        return false;
    };

    crate::timeline::search::cancel_destination(s);
    let ticket = s.notifications.supersede_navigation();

    if !is_active_tab {
        tabs::select_destination(s, &target.tab_key, tx);
        let switched_ok = s.workspace.as_ref().is_some_and(|ui| {
            ui.active_key() == target.tab_key
                && authorized_tab(ui, ui.active, s).is_some_and(|tab| {
                    tab.matches_target(target)
                        && tab.admits_session(s, &target.session_id)
                        && tab.can_open_session(ui, s, &target.session_id)
                })
        });
        if !switched_ok {
            return false;
        }
    } else {
        super::super::hooks::dismiss_outside_panels(s, tx);
    }

    let already_active = !s.screen.is_launcher()
        && active_session(s) == Some(target.session_id.as_str())
        && s.phase != crate::Phase::Failed;
    super::super::hooks::launcher_choose_destination(
        s,
        target.session_id.clone(),
        Some(ticket),
        tx,
    );
    if already_active {
        reveal_active_session_safely(s, tx);
    }
    true
}
