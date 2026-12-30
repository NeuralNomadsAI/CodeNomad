use super::{NotificationTarget, RightPanelTab, Workspace};
use crate::{State, backend::Backend, catalog::Project, settings::notification_routing::Category};
use codenomad_client::{missions::RequestIdentity, transport::WorkspaceEvent};
use rune::Tx;

pub(crate) trait ShellTabState {
    fn apply(self: Box<Self>, s: &mut State);
    fn workspace_id(&self) -> Option<&str>;
    fn deliver_event(&mut self, event: &WorkspaceEvent);
    fn set_online(&mut self, online: bool);
    fn disconnect_dead_workspace(&mut self, workspace_id: &str);
}

#[derive(Clone, Copy)]
pub(crate) struct ShellHooks {
    pub(crate) park_shell_panels: fn(&mut State) -> Box<dyn ShellTabState>,
    pub(crate) prepare_take_shell_panels: fn(&mut State),
    pub(crate) suspend_shell_panels_for_stash: fn(&mut State),
    pub(crate) dismiss_outside_panels: fn(&mut State, &mut Tx),
    pub(crate) modal_open: fn(&State) -> bool,
    pub(crate) launcher_replaces_project: fn(&State) -> bool,
    pub(crate) right_panel_visible: fn(&State) -> bool,
    pub(crate) right_panel_shown_tab: fn(&State) -> RightPanelTab,
    pub(crate) resolve_right_panel_tab: fn(Option<RightPanelTab>, bool) -> RightPanelTab,
    pub(crate) panel_reads_deferred: fn(&State) -> bool,
    pub(crate) abort_blank_cleanup_for_session: fn(&mut State, &str),
    pub(crate) abort_blank_cleanup_for_project: fn(&mut State, &str),
    pub(crate) abort_blank_cleanup_if_protected: fn(&mut State),
    pub(crate) emit_notification: fn(&mut State, Category, Option<String>, String),
    pub(crate) emit_notification_from: fn(&mut State, Backend, Category, String, bool),
    pub(crate) collect_notifications:
        fn(&mut State, &dyn Fn(&State) -> Option<(NotificationTarget, String)>),
    pub(crate) on_session_archive_changed: fn(&mut State, &str, bool),
    pub(crate) on_worktrees_changed: fn(&mut State, &str),
    pub(crate) temporary_base_name: fn() -> String,
    pub(crate) temporary_request_close: fn(&mut State, &str, &mut Tx) -> bool,
    pub(crate) temporary_queue_close_after_restore: fn(&mut State, &str),
    pub(crate) temporary_dismiss_for_tab: fn(&mut State, &str),
    pub(crate) temporary_bump_reconcile_epoch: fn(&mut State),
    pub(crate) launcher_restore: fn(&mut State, Workspace),
    pub(crate) launcher_restore_opened: fn(&mut State, Project, Workspace),
    pub(crate) launcher_choose_child_ticket: fn(&mut State, String, Option<u64>, &mut Tx),
    pub(crate) launcher_choose_destination: fn(&mut State, String, Option<u64>, &mut Tx),
    pub(crate) launcher_choose_mission_conversation:
        fn(&mut State, String, Option<(u64, u64)>, Option<RequestIdentity>, &mut Tx),
    pub(crate) launcher_remember_sidecar_recent: fn(&mut State, &str, u64),
    pub(crate) launcher_remember_remote_sidecar: fn(&mut State, Backend, &str),
}

#[derive(Clone, Copy)]
pub(crate) struct ComposerHooks {
    pub(crate) default_budget_bytes: usize,
    pub(crate) capture: fn(&mut State),
    pub(crate) draft_changed: fn(&mut State, &mut Tx),
    pub(crate) finish_saved_command: fn(&mut State, &str, bool),
    pub(crate) confirm_unconfirmed: fn(&mut State, &str),
    pub(crate) note_unconfirmed: fn(&mut State, &str),
    pub(crate) reconcile_saved_shells: fn(&mut State, Option<&str>),
    pub(crate) release_prompt: fn(&mut State, &str),
    pub(crate) window_inline_usage_without_history:
        fn(&State, &mut std::collections::HashSet<usize>, bool) -> (usize, usize),
    pub(crate) attachment_draft_admissible: fn(&State) -> bool,
    pub(crate) pasted_draft_admissible: fn(&State) -> bool,
    pub(crate) enforce_recall_budget: fn(&mut State, i64),
}

#[derive(Clone, Copy)]
pub(crate) struct ChatHooks {
    pub(crate) capture: fn(&mut State),
    pub(crate) restore_files_mode: fn(&mut State),
    pub(crate) mission_event: fn(&mut State, Option<&WorkspaceEvent>),
    pub(crate) note_session_deleted: fn(&mut State),
    pub(crate) session_parent_id: fn(&State, &str) -> Option<String>,
    pub(crate) switch_tab_for_child: fn(&mut State, &str, String, u64, &mut Tx) -> bool,
}

fn enforce_recall_budget(s: &mut State, protected_recall_id: i64) {
    let _ = super::memory_budget::enforce_with_recall(
        s,
        super::memory_budget::Limits::default_for_platform(),
        Some(protected_recall_id),
    );
}

impl ShellHooks {
    pub(crate) fn right_panel_is_status(&self, s: &State) -> bool {
        (self.right_panel_shown_tab)(s) == RightPanelTab::Status
    }

    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub(crate) fn can_new_tab(&self, s: &State) -> bool {
        super::state::can_new(s)
    }

    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub(crate) fn new_tab(&self, s: &mut State, tx: &mut Tx) {
        super::state::new_tab(s, tx);
    }

    pub(crate) fn chat(&self) -> ChatHooks {
        ChatHooks {
            capture: super::state::capture,
            restore_files_mode: super::state::restore_files_mode,
            mission_event: super::state::mission_event,
            note_session_deleted: super::state::note_session_deleted,
            session_parent_id: super::state::session_parent_id,
            switch_tab_for_child: super::state::switch_tab_for_child,
        }
    }

    pub(crate) fn composer(&self) -> ComposerHooks {
        ComposerHooks {
            default_budget_bytes: super::memory_budget::Limits::default_for_platform().global_bytes,
            capture: super::state::capture,
            draft_changed: super::state::draft_changed,
            finish_saved_command: super::state::finish_saved_command,
            confirm_unconfirmed: super::state::confirm_unconfirmed,
            note_unconfirmed: super::state::note_unconfirmed,
            reconcile_saved_shells: super::state::reconcile_saved_shells,
            release_prompt: super::state::release_prompt,
            window_inline_usage_without_history: super::state::window_inline_usage_without_history,
            attachment_draft_admissible: super::state::attachment_draft_admissible,
            pasted_draft_admissible: super::state::pasted_draft_admissible,
            enforce_recall_budget,
        }
    }
}

pub(super) fn park_shell_panels(s: &mut State) -> Box<dyn ShellTabState> {
    let f = s.workspace_hooks.park_shell_panels;
    f(s)
}

pub(super) fn prepare_take_shell_panels(s: &mut State) {
    let f = s.workspace_hooks.prepare_take_shell_panels;
    f(s);
}

pub(super) fn suspend_shell_panels_for_stash(s: &mut State) {
    let f = s.workspace_hooks.suspend_shell_panels_for_stash;
    f(s);
}

pub(super) fn dismiss_outside_panels(s: &mut State, tx: &mut Tx) {
    let f = s.workspace_hooks.dismiss_outside_panels;
    f(s, tx);
}

pub(super) fn modal_open(s: &State) -> bool {
    (s.workspace_hooks.modal_open)(s)
}

pub(super) fn launcher_replaces_project(s: &State) -> bool {
    (s.workspace_hooks.launcher_replaces_project)(s)
}

pub(super) fn right_panel_visible(s: &State) -> bool {
    (s.workspace_hooks.right_panel_visible)(s)
}

pub(super) fn right_panel_shown_tab(s: &State) -> RightPanelTab {
    (s.workspace_hooks.right_panel_shown_tab)(s)
}

pub(super) fn resolve_right_panel_tab(
    s: &State,
    saved: Option<RightPanelTab>,
    mission_supported: bool,
) -> RightPanelTab {
    (s.workspace_hooks.resolve_right_panel_tab)(saved, mission_supported)
}

pub(super) fn panel_reads_deferred(s: &State) -> bool {
    (s.workspace_hooks.panel_reads_deferred)(s)
}

pub(super) fn abort_blank_cleanup_for_session(s: &mut State, session_id: &str) {
    let f = s.workspace_hooks.abort_blank_cleanup_for_session;
    f(s, session_id);
}

pub(super) fn abort_blank_cleanup_for_project(s: &mut State, project_id: &str) {
    let f = s.workspace_hooks.abort_blank_cleanup_for_project;
    f(s, project_id);
}

pub(super) fn abort_blank_cleanup_if_protected(s: &mut State) {
    let f = s.workspace_hooks.abort_blank_cleanup_if_protected;
    f(s);
}

pub(super) fn emit_notification(
    s: &mut State,
    category: Category,
    title: Option<String>,
    body: String,
) {
    let f = s.workspace_hooks.emit_notification;
    f(s, category, title, body);
}

pub(super) fn emit_notification_from(
    s: &mut State,
    backend: Backend,
    category: Category,
    body: String,
    error: bool,
) {
    let f = s.workspace_hooks.emit_notification_from;
    f(s, backend, category, body, error);
}

pub(super) fn collect_notifications(
    s: &mut State,
    target: &dyn Fn(&State) -> Option<(NotificationTarget, String)>,
) {
    let f = s.workspace_hooks.collect_notifications;
    f(s, target);
}

pub(super) fn on_session_archive_changed(s: &mut State, session_id: &str, archived: bool) {
    let f = s.workspace_hooks.on_session_archive_changed;
    f(s, session_id, archived);
}

pub(super) fn on_worktrees_changed(s: &mut State, workspace_id: &str) {
    let f = s.workspace_hooks.on_worktrees_changed;
    f(s, workspace_id);
}

pub(super) fn temporary_request_close(s: &mut State, tab_key: &str, tx: &mut Tx) -> bool {
    let f = s.workspace_hooks.temporary_request_close;
    f(s, tab_key, tx)
}

pub(super) fn temporary_queue_close_after_restore(s: &mut State, tab_key: &str) {
    let f = s.workspace_hooks.temporary_queue_close_after_restore;
    f(s, tab_key);
}

pub(super) fn temporary_dismiss_for_tab(s: &mut State, tab_key: &str) {
    let f = s.workspace_hooks.temporary_dismiss_for_tab;
    f(s, tab_key);
}

pub(super) fn temporary_bump_reconcile_epoch(s: &mut State) {
    let f = s.workspace_hooks.temporary_bump_reconcile_epoch;
    f(s);
}

pub(super) fn launcher_restore(s: &mut State, saved: Workspace) {
    let f = s.workspace_hooks.launcher_restore;
    f(s, saved);
}

pub(super) fn launcher_restore_opened(s: &mut State, project: Project, saved: Workspace) {
    let f = s.workspace_hooks.launcher_restore_opened;
    f(s, project, saved);
}

pub(super) fn launcher_choose_child_ticket(
    s: &mut State,
    id: String,
    ticket: Option<u64>,
    tx: &mut Tx,
) {
    let f = s.workspace_hooks.launcher_choose_child_ticket;
    f(s, id, ticket, tx);
}

pub(super) fn launcher_choose_destination(
    s: &mut State,
    id: String,
    ticket: Option<u64>,
    tx: &mut Tx,
) {
    let f = s.workspace_hooks.launcher_choose_destination;
    f(s, id, ticket, tx);
}

pub(super) fn launcher_choose_mission_conversation(
    s: &mut State,
    id: String,
    mission_epoch: Option<(u64, u64)>,
    question: Option<RequestIdentity>,
    tx: &mut Tx,
) {
    let f = s.workspace_hooks.launcher_choose_mission_conversation;
    f(s, id, mission_epoch, question, tx);
}

pub(super) fn launcher_remember_sidecar_recent(s: &mut State, sidecar_id: &str, now_ms: u64) {
    let f = s.workspace_hooks.launcher_remember_sidecar_recent;
    f(s, sidecar_id, now_ms);
}

pub(super) fn launcher_remember_remote_sidecar(s: &mut State, backend: Backend, id: &str) {
    let f = s.workspace_hooks.launcher_remember_remote_sidecar;
    f(s, backend, id);
}
