use crate::{
    State,
    workspace::{ShellHooks, ShellTabState},
};
use codenomad_client::transport::WorkspaceEvent;

struct ParkedStatusPanels {
    status_permissions: Box<super::status_permissions::Permissions>,
    status_services: Box<super::status_services::Services>,
    status_usage: Box<super::status_usage::Panel>,
}

impl ShellTabState for ParkedStatusPanels {
    fn apply(self: Box<Self>, s: &mut State) {
        s.status_permissions = self.status_permissions;
        s.status_services = self.status_services;
        s.status_usage = self.status_usage;
    }

    fn workspace_id(&self) -> Option<&str> {
        self.status_services.workspace_id()
    }

    fn deliver_event(&mut self, event: &WorkspaceEvent) {
        self.status_services.event(event);
    }

    fn set_online(&mut self, online: bool) {
        self.status_services.online(online);
    }

    fn disconnect_dead_workspace(&mut self, workspace_id: &str) {
        #[cfg(target_arch = "wasm32")]
        self.status_permissions.online(false);
        #[cfg(not(target_arch = "wasm32"))]
        self.status_permissions.detach();
        self.status_services.online(false);
        self.status_usage.disconnect();
        if self.status_services.workspace_id() == Some(workspace_id) {
            self.status_services.event(&WorkspaceEvent::Stopped {
                workspace_id: workspace_id.to_owned(),
                deleted: false,
                temporary_retained: false,
            });
        }
    }
}

fn park_shell_panels(s: &mut State) -> Box<dyn ShellTabState> {
    Box::new(ParkedStatusPanels {
        status_permissions: std::mem::take(&mut s.status_permissions),
        status_services: std::mem::take(&mut s.status_services),
        status_usage: std::mem::take(&mut s.status_usage),
    })
}

fn prepare_take_shell_panels(s: &mut State) {
    s.status_services.cancel_mcp_oauth();
}

fn suspend_shell_panels_for_stash(s: &mut State) {
    s.status_permissions.show(false);
    s.status_services.show(false);
    s.status_services.close_customization();
    s.status_usage.suspend();
}

static HOOKS: ShellHooks = ShellHooks {
    park_shell_panels,
    prepare_take_shell_panels,
    suspend_shell_panels_for_stash,
    dismiss_outside_panels: super::Panels::dismiss_outside,
    modal_open: super::shortcuts::modal_open,
    launcher_replaces_project: super::launcher_replaces_project,
    right_panel_visible: super::right_panel_visible,
    right_panel_shown_tab: super::right_panel_shown_tab,
    resolve_right_panel_tab: super::right_panel_resolve_tab,
    panel_reads_deferred: super::panel_reads_deferred,
    abort_blank_cleanup_for_session: super::blank_cleanup::abort_for_session,
    abort_blank_cleanup_for_project: super::blank_cleanup::abort_for_project,
    abort_blank_cleanup_if_protected: super::blank_cleanup::abort_if_protected,
    emit_notification: |s, category, title, body| {
        super::notifications::emit(s, category, title, body);
    },
    emit_notification_from: super::notifications::emit_from,
    collect_notifications: |s, target| {
        super::notifications::collect(s, target);
    },
    on_session_archive_changed: super::session_actions::archive_changed,
    on_worktrees_changed: super::worktree_dialogs::on_worktrees_changed,
    temporary_base_name: super::temporary::base_name,
    temporary_request_close: super::temporary::request_close,
    temporary_queue_close_after_restore: super::temporary::queue_close_after_restore,
    temporary_dismiss_for_tab: super::temporary::dismiss_for_tab,
    temporary_bump_reconcile_epoch: super::temporary::bump_reconcile_epoch,
    launcher_restore: crate::launcher::restore,
    launcher_restore_opened: crate::launcher::restore_opened,
    launcher_choose_child_ticket: crate::launcher::choose_child_ticket,
    launcher_choose_destination: crate::launcher::choose_destination,
    launcher_choose_mission_conversation: crate::launcher::choose_mission_conversation,
    launcher_remember_sidecar_recent: crate::launcher::remember_sidecar_recent,
    launcher_remember_remote_sidecar: crate::launcher::remote_sidecars::remember,
};

pub(crate) fn workspace_hooks() -> &'static ShellHooks {
    &HOOKS
}

static SETTINGS_HOOKS: crate::settings::Hooks = crate::settings::Hooks {
    apply_sidecar_preview_events: super::apply_sidecar_preview_events,
    refresh_chat_for_filter_change: crate::chat::reader::refresh_for_filter_change,
    unbind_pictures_for_connection: crate::workspace::unbind_pictures_for_connection,
    forget_saved_transcripts: crate::chat::session_cache::forget_saved,
    #[cfg(not(target_arch = "wasm32"))]
    expire_direct_authentication: crate::chat::authentication::expired,
    choose_session_after: crate::launcher::choose_after,
    invalidate_saved_server: crate::launcher::saved_server::invalidate_selection,
    restore_saved_server: crate::launcher::saved_server::restore,
    select_saved_server: crate::launcher::saved_server::select,
};

pub(crate) fn settings_hooks() -> &'static crate::settings::Hooks {
    &SETTINGS_HOOKS
}

fn worktree_menu_blocked(s: &State) -> bool {
    s.shell.has_floating() || super::shortcut_blocked_for_menu(s)
}

static GIT_HOOKS: crate::git::ShellHooks = crate::git::ShellHooks {
    observe_git_inventory: super::worktree_dialogs::observe_git_inventory,
    restore_reading_position: super::restore_reading_position,
    open_worktree_create: super::worktree_dialogs::open_create,
    open_worktree_folder: super::workspace_open::open_worktree_folder,
    open_worktree_delete: super::worktree_dialogs::open_delete,
    worktree_menu_blocked,
};

pub(crate) fn git_hooks() -> &'static crate::git::ShellHooks {
    &GIT_HOOKS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Screen, backend::Backend, catalog::Project, launcher::Launcher, workspace};
    use rune::Tx;
    use rune_theme_codenomad::tabs::TabKind;

    fn workspace_state_with_launcher(chat: bool) -> State {
        let mut s = crate::init();
        let mut launcher = Launcher::fixture();
        launcher.connection = Some(Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
        s.screen = if chat {
            Screen::Chat {
                launcher: Some(Box::new(launcher)),
            }
        } else {
            Screen::Launcher(Box::new(launcher))
        };
        let mut ui = workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        s
    }

    fn saved_workspace(folder: &str, temporary: bool) -> workspace::Workspace {
        workspace::Workspace {
            backend_id: None,
            server_id: None,
            folder: folder.into(),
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
    fn parked_shell_panels_isolate_tabs_deliver_detached_events_and_restore_on_apply() {
        let mut s = crate::init();
        let mut backend_a = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend_a.workspace = "ws-a".into();
        s.status_services.bind(&backend_a);
        s.status_services.customize.popover_open = true;
        assert_eq!(s.status_services.workspace_id(), Some("ws-a"));

        let suspend = s.workspace_hooks.suspend_shell_panels_for_stash;
        suspend(&mut s);
        assert!(!s.status_services.customize.popover_open);

        let parked = park_shell_panels(&mut s);
        assert_eq!(parked.workspace_id(), Some("ws-a"));
        assert_eq!(s.status_services.workspace_id(), None);

        let mut backend_b = backend_a.clone();
        backend_b.workspace = "ws-b".into();
        s.status_services.bind(&backend_b);
        assert_eq!(s.status_services.workspace_id(), Some("ws-b"));

        let cached_b = workspace::Cache::take(&mut s);
        assert_eq!(s.status_services.workspace_id(), None);

        let mut parked_a = parked;
        parked_a.set_online(false);
        parked_a.deliver_event(&WorkspaceEvent::IntegrationCatalogChanged {
            fetched_at: "2026-01-01T00:00:00Z".into(),
        });
        parked_a.disconnect_dead_workspace("ws-a");
        parked_a.apply(&mut s);
        assert_eq!(s.status_services.workspace_id(), Some("ws-a"));

        cached_b.apply(&mut s);
        assert_eq!(s.status_services.workspace_id(), Some("ws-b"));
    }

    #[test]
    fn tab_switch_reorder_and_close_preserve_ownership_and_dismiss_shell_overlays() {
        let mut s = workspace_state_with_launcher(false);
        let mut tx = Tx::default();
        workspace::new_tab(&mut s, &mut tx);
        workspace::new_tab(&mut s, &mut tx);

        let projection = workspace::tab_strip_projection(&s).expect("projection");
        let ids: Vec<&str> = projection.tabs.iter().map(|tab| tab.id.as_str()).collect();
        assert_eq!(ids, vec!["tab-0", "tab-1", "tab-2"]);
        assert_eq!(projection.active_id.as_deref(), Some("tab-2"));

        // Re-selecting the active tab dismisses outside shell overlays through the hook.
        s.shell.header_menu_open = true;
        workspace::select(&mut s, "tab-2", &mut tx);
        assert!(!s.shell.header_menu_open);

        workspace::select(&mut s, "tab-0", &mut tx);
        assert_eq!(s.workspace.as_ref().unwrap().active_key(), "tab-0");

        workspace::move_tab(&mut s, "tab-2", "tab-0", false, &mut tx);
        let reordered = workspace::tab_strip_projection(&s).expect("reordered projection");
        let reordered_ids: Vec<&str> = reordered.tabs.iter().map(|tab| tab.id.as_str()).collect();
        assert_eq!(reordered_ids, vec!["tab-2", "tab-0", "tab-1"]);
        assert_eq!(reordered.active_id.as_deref(), Some("tab-0"));

        // Closing the active tab dismisses shell overlays and falls back to the last visited tab.
        s.shell.header_menu_open = true;
        workspace::close(&mut s, "tab-0", &mut tx);
        assert!(!s.shell.header_menu_open);
        assert_eq!(s.workspace.as_ref().unwrap().active_key(), "tab-2");

        // Closing all remaining tabs leaves one fresh Blank tab and renders cleanly through shell::tab_strip.
        workspace::close(&mut s, "tab-2", &mut tx);
        workspace::close(&mut s, "tab-1", &mut tx);
        let final_projection = workspace::tab_strip_projection(&s).expect("final projection");
        assert_eq!(final_projection.tabs.len(), 1);
        assert_eq!(final_projection.tabs[0].kind, TabKind::Blank);
        assert!(!final_projection.tabs[0].is_workspace);
        let _ = super::super::tab_strip::strip(&s, false, false);
    }

    #[test]
    fn workspace_owns_notification_targets_and_publishes_icon_status() {
        let mut s = workspace_state_with_launcher(true);
        let project = Project {
            id: "ws-alpha".into(),
            path: "/projects/alpha".into(),
            temporary: false,
        };
        workspace::opened(&mut s, &project);
        let mut session_backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        session_backend.workspace = "ws-alpha".into();
        session_backend.session = "ses-alpha".into();
        let _ = workspace::bound(&mut s, &session_backend);

        let (target, title) = workspace::notification_target(&s).expect("notification target");
        assert_eq!(title, "alpha");
        assert_eq!(target.tab.as_deref(), Some("tab-0"));
        assert_eq!(target.workspace, "ws-alpha");
        assert_eq!(target.session, "ses-alpha");
        assert!(workspace::owns_notification(&s, &target));
        assert_eq!(
            workspace::tab_is_temporary_workspace(&s, "tab-0"),
            Some(false)
        );

        let mut stale_occurrence = target.clone();
        stale_occurrence.occurrence = 99;
        assert!(!workspace::owns_notification(&s, &stale_occurrence));

        let mut foreign_backend = target.clone();
        foreign_backend.backend_url = "http://127.0.0.1:9999/".into();
        assert!(!workspace::owns_notification(&s, &foreign_backend));
        assert!(!target.same_event_scope(&foreign_backend));

        let attested_a = workspace::NotificationTarget {
            server: Some("srv-1".into()),
            ..target.clone()
        };
        let attested_b = workspace::NotificationTarget {
            backend_url: "https://relay.example/".into(),
            server: Some("srv-1".into()),
            ..target.clone()
        };
        assert!(attested_a.same_event_scope(&attested_b));

        workspace::fixture_session_marker(
            &mut s,
            "ses-wait",
            None,
            workspace::SessionRowStatus::NeedsPermission,
        );
        workspace::fixture_session_marker(
            &mut s,
            "ses-work",
            None,
            workspace::SessionRowStatus::Working,
        );
        let status = workspace::icon_session_status(&s);
        assert_eq!(
            status,
            workspace::SessionStatus {
                waiting: 1,
                finished: 0,
                busy: true,
            }
        );
        super::super::notifications::publish_icon_status(&mut s);
    }

    #[test]
    fn snapshot_restoration_and_temporary_hooks_flow_from_workspace_to_shell() {
        let mut s = workspace_state_with_launcher(false);
        let snapshot = workspace::Snapshot {
            revision: 3,
            saved_at: 100,
            panel_widths: [None, None],
            file_wrap: None,
            tabs: vec![
                workspace::Tab::Workspace(saved_workspace("/repos/alpha", false)),
                workspace::Tab::Workspace(saved_workspace("/tmp/temp-1", true)),
                workspace::Tab::Blank,
            ],
            active: Some(1),
        };
        s.workspace.as_mut().unwrap().fixture_hydrate(snapshot);

        let projection = workspace::tab_strip_projection(&s).expect("restored projection");
        assert_eq!(projection.tabs.len(), 3);
        assert_eq!(projection.active_id.as_deref(), Some("tab-1"));
        assert_eq!(projection.tabs[0].title, "alpha");
        assert_eq!(projection.tabs[0].kind, TabKind::Folder);
        assert!(projection.tabs[0].is_workspace);
        assert_eq!(projection.tabs[1].kind, TabKind::Temporary);
        assert!(!projection.tabs[1].title.is_empty());
        assert!(projection.tabs[1].is_workspace);
        assert_eq!(projection.tabs[2].kind, TabKind::Blank);
        assert!(!projection.tabs[2].is_workspace);

        assert_eq!(
            workspace::tab_is_temporary_workspace(&s, "tab-0"),
            Some(false)
        );
        assert_eq!(
            workspace::tab_is_temporary_workspace(&s, "tab-1"),
            Some(true)
        );
        assert_eq!(workspace::tab_is_temporary_workspace(&s, "tab-2"), None);
        assert_eq!(
            workspace::tab_rename_seed(&s, "tab-0").as_deref(),
            Some("alpha")
        );
        assert!(workspace::tab_rename_seed(&s, "tab-1").is_some_and(|name| !name.is_empty()));

        // Opening two temporary projects resolves names through the temporary_base_name hook.
        let mut tx = Tx::default();
        workspace::new_tab(&mut s, &mut tx);
        let temp_a = Project {
            id: "ws-temp-a".into(),
            path: "/tmp/temp-a".into(),
            temporary: true,
        };
        workspace::opened(&mut s, &temp_a);
        let first_key = s.workspace.as_ref().unwrap().active_key().to_owned();
        let first_name = workspace::tab_rename_seed(&s, &first_key).expect("first temp name");
        assert!(!first_name.is_empty());

        workspace::new_tab(&mut s, &mut tx);
        let temp_b = Project {
            id: "ws-temp-b".into(),
            path: "/tmp/temp-b".into(),
            temporary: true,
        };
        workspace::opened(&mut s, &temp_b);
        let second_key = s.workspace.as_ref().unwrap().active_key().to_owned();
        let second_name = workspace::tab_rename_seed(&s, &second_key).expect("second temp name");
        assert_ne!(first_name, second_name);

        // Session archive notification hook updates shell selection without workspace -> shell import.
        super::super::session_actions::toggle_selected_many(
            &mut s,
            vec!["ses-arch".into()],
            true,
            &mut tx,
        );
        assert!(super::super::session_actions::is_selected(&s, "ses-arch"));
        let on_archive = s.workspace_hooks.on_session_archive_changed;
        on_archive(&mut s, "ses-arch", true);
        assert!(!super::super::session_actions::is_selected(&s, "ses-arch"));
    }
}
