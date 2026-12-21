use super::super::{
    Backend, Entry, Project, Session, State, Tab, Ui, Workspace, busy,
    catalogue::families::exact_key, idle_markers::same_host_binding, mission_confirmation,
    mission_delete_open, same_folder, strip,
};
use super::SessionTarget;
use codenomad_client::settings::servers::{RemoteServerProfile, display_name, same_destination};
use std::collections::HashSet;

#[derive(Clone, Copy)]
pub(super) struct WindowGuards {
    confirmation_blocked: bool,
    same_tab_busy: bool,
    tab_switch_busy: bool,
    launcher_can_select: bool,
}

impl WindowGuards {
    pub(super) fn evaluate(s: &State) -> Self {
        Self {
            confirmation_blocked: confirmation_blocked(s),
            same_tab_busy: same_tab_busy(s),
            tab_switch_busy: busy(s),
            launcher_can_select: s
                .screen
                .launcher()
                .is_some_and(|launcher| launcher.can_select_session()),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct TabOpenGuard {
    can_reveal_active: bool,
    can_change_session: bool,
}

impl TabOpenGuard {
    pub(super) fn can_open(self, is_active_session: bool) -> bool {
        if is_active_session {
            self.can_reveal_active
        } else {
            self.can_change_session
        }
    }
}

pub(super) struct AuthorizedTab<'a> {
    pub(super) index: usize,
    pub(super) entry: &'a Entry,
    pub(super) saved: &'a Workspace,
    pub(super) project: &'a Project,
    pub(super) backend: &'a Backend,
    pub(super) is_active: bool,
    pub(super) sessions: &'a [Session],
    pub(super) linked_rows: &'a [Session],
    pub(super) active_session_id: Option<&'a str>,
    pub(super) active_chat_title: Option<&'a str>,
    pub(super) server_id: Option<&'a str>,
    pub(super) selected_server: Option<&'a super::super::super::saved_server::Selection>,
    pub(super) project_root: Option<(bool, String)>,
    pub(super) owned_directories: Option<&'a HashSet<(bool, String)>>,
    pub(super) nested_open_tabs: Vec<(bool, String)>,
}

fn is_saved_server_profile(saved: &Workspace) -> bool {
    saved
        .backend_id
        .as_deref()
        .is_some_and(|id| !matches!(id, "web" | "external"))
}

pub(super) fn global_auth_blocked(s: &State) -> bool {
    #[cfg(target_arch = "wasm32")]
    if crate::platform::pairing::required(s) {
        return true;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if crate::chat::authentication::open(s) {
        return true;
    }
    false
}

pub(super) fn confirmation_blocked(s: &State) -> bool {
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

pub(super) fn authorized_tab<'a>(
    ui: &'a Ui,
    index: usize,
    s: &'a State,
) -> Option<AuthorizedTab<'a>> {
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
        if launcher
            .host_version_meta()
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
            if let Some(host) = launcher.host()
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
            if let Some(host) = launcher.host()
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
            let home = launcher.host()?;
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
                    || saved.server_id.as_deref() != launcher.host_server_id())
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
    pub(super) fn matches_target(&self, target: &SessionTarget) -> bool {
        let tab = &target.tab;
        self.entry.key == tab.tab_key
            && self.saved.occurrence == tab.occurrence
            && self.project.id == tab.workspace_id
            && same_folder(&self.saved.folder, &tab.folder)
            && self.saved.backend_id == tab.backend_id
            && self.backend.base == tab.backend_url
            && self.server_id == tab.server_id.as_deref()
    }

    pub(super) fn open_guard(&self, ui: &Ui, s: &State, window: WindowGuards) -> TabOpenGuard {
        if window.confirmation_blocked {
            return TabOpenGuard {
                can_reveal_active: false,
                can_change_session: false,
            };
        }
        let base_ok = if self.is_active {
            !window.same_tab_busy && window.launcher_can_select
        } else {
            !window.tab_switch_busy
                && !self
                    .entry
                    .cache
                    .as_ref()
                    .is_some_and(super::super::Cache::has_file_confirmation)
        };
        if !base_ok {
            return TabOpenGuard {
                can_reveal_active: false,
                can_change_session: false,
            };
        }
        TabOpenGuard {
            can_reveal_active: true,
            can_change_session: ui.entry_can_change_session(self.index, s),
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
}

pub(super) fn disambiguated_labels(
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
