//! Safe, read-only enumeration and revalidated navigation to loaded sessions
//! across authorized open project tabs in this window.
mod authorize;
mod walk;

use self::authorize::{AuthorizedTab, WindowGuards, authorized_tab, disambiguated_labels};
use super::{State, Tx, Ui, active_session, close_mission_reader, tabs};
use std::{cell::OnceCell, rc::Rc};

#[derive(Debug, PartialEq, Eq, Hash)]
pub(super) struct TabIdentity {
    pub(super) tab_key: String,
    pub(super) occurrence: u64,
    pub(super) workspace_id: String,
    pub(super) folder: String,
    pub(super) backend_id: Option<String>,
    pub(super) backend_url: String,
    pub(super) server_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SessionTarget {
    pub(super) tab: Rc<TabIdentity>,
    pub(super) session_id: Rc<str>,
}

impl SessionTarget {
    pub(crate) fn tab_key(&self) -> &str {
        &self.tab.tab_key
    }

    pub(crate) fn session_id(&self) -> &str {
        &self.session_id
    }
}

#[derive(Clone, Copy)]
pub(crate) struct LoadedSessionCandidate<'a> {
    pub(crate) session_id: &'a str,
    pub(crate) title: &'a str,
    pub(crate) project_label: &'a str,
    pub(crate) server_label: Option<&'a str>,
    pub(crate) can_open: bool,
    pub(super) tab_index: usize,
    pub(super) tab_identity: &'a OnceCell<Rc<TabIdentity>>,
    pub(super) tab_key: &'a str,
    pub(super) occurrence: u64,
    pub(super) workspace_id: &'a str,
    pub(super) folder: &'a str,
    pub(super) backend_id: Option<&'a str>,
    pub(super) backend_url: &'a str,
    pub(super) server_id: Option<&'a str>,
}

impl LoadedSessionCandidate<'_> {
    /// Tab index within the current `visit_loaded_session_targets` pass, usable to
    /// deduplicate per-tab display strings without cloning them per session.
    pub(crate) fn tab_index(&self) -> usize {
        self.tab_index
    }

    pub(crate) fn target(&self) -> SessionTarget {
        let tab = Rc::clone(self.tab_identity.get_or_init(|| {
            Rc::new(TabIdentity {
                tab_key: self.tab_key.to_owned(),
                occurrence: self.occurrence,
                workspace_id: self.workspace_id.to_owned(),
                folder: self.folder.to_owned(),
                backend_id: self.backend_id.map(str::to_owned),
                backend_url: self.backend_url.to_owned(),
                server_id: self.server_id.map(str::to_owned),
            })
        }));
        SessionTarget {
            tab,
            session_id: Rc::from(self.session_id),
        }
    }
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
    if !ui.ready || authorize::global_auth_blocked(s) {
        return;
    }
    let mut tabs_list = Vec::with_capacity(ui.entries.len());
    if let Some(active) = authorized_tab(ui, ui.active, s) {
        tabs_list.push(active);
    }
    for index in 0..ui.entries.len() {
        if index != ui.active
            && let Some(tab) = authorized_tab(ui, index, s)
        {
            tabs_list.push(tab);
        }
    }
    if tabs_list.is_empty() {
        return;
    }
    let window_guards = WindowGuards::evaluate(s);
    let profiles = tabs_list
        .iter()
        .any(|tab| tab.selected_server.is_some())
        .then(|| crate::settings::remote_servers_snapshot(s));
    let labels = disambiguated_labels(
        &tabs_list,
        s.workspace_hooks.temporary_base_name,
        profiles.as_deref(),
    );
    for (tab_index, (tab, (project_label, server_label))) in
        tabs_list.iter().zip(&labels).enumerate()
    {
        let tab_guard = tab.open_guard(ui, s, window_guards);
        let tab_identity = OnceCell::new();
        tab.visit_sessions(
            s,
            tab_index,
            &tab_identity,
            tab_guard,
            project_label,
            server_label.as_deref(),
            &mut visit,
        );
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
        .position(|entry| entry.key == target.tab.tab_key)?;
    let tab = authorized_tab(ui, index, s)?;
    let window_guards = WindowGuards::evaluate(s);
    let tab_guard = tab.open_guard(ui, s, window_guards);
    (tab.matches_target(target)
        && tab.admits_session(s, &target.session_id)
        && tab_guard.can_open(tab.active_session_id == Some(target.session_id.as_ref())))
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
    if authorize::confirmation_blocked(s) || super::super::hooks::modal_open(s) {
        return false;
    }
    let Some(is_active_tab) = s
        .workspace
        .as_ref()
        .and_then(|ui| find_admitted_target(ui, s, target).map(|tab| tab.is_active))
    else {
        return false;
    };

    let ticket = s.notifications.supersede_navigation();

    if !is_active_tab {
        tabs::select_destination(s, &target.tab.tab_key, tx);
        let switched_ok = s.workspace.as_ref().is_some_and(|ui| {
            ui.active_key() == target.tab.tab_key && find_admitted_target(ui, s, target).is_some()
        });
        if !switched_ok {
            return false;
        }
    } else {
        super::super::hooks::dismiss_outside_panels(s, tx);
    }

    let already_active = !s.screen.is_launcher()
        && active_session(s) == Some(target.session_id.as_ref())
        && s.phase != crate::Phase::Failed;
    super::super::hooks::launcher_choose_destination(
        s,
        target.session_id.to_string(),
        Some(ticket),
        tx,
    );
    if already_active {
        reveal_active_session_safely(s, tx);
    }
    true
}
