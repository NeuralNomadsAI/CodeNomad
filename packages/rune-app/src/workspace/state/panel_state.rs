use super::{State, Tab, Ui};
use crate::{missions, workspace::RightPanelTab};
use codenomad_client::transport::WorkspaceEvent;
use rune::{El, edit::TextEdit};
use rune_theme_codenomad::layout::Layout;

pub fn file_wrap(s: &State) -> bool {
    s.shell.file_wrap
}

pub fn toggle_file_wrap(s: &mut State) {
    s.shell.file_wrap = !s.shell.file_wrap;
    #[cfg(target_arch = "wasm32")]
    crate::platform::storage::set_browser_file_wrap(s.shell.file_wrap);
    if let Some(ui) = &mut s.workspace {
        ui.file_wrap = Some(s.shell.file_wrap);
        ui.changed();
    }
}

pub fn panel_width(s: &mut State, index: usize, width: u16) {
    if let Some(ui) = &mut s.workspace
        && ui.panel_widths[index] != Some(width)
    {
        #[cfg(target_arch = "wasm32")]
        super::super::panel_layout::save_browser(index, width);
        ui.panel_widths[index] = Some(width);
        ui.persistence
            .save_panel_widths(ui.panel_widths, s.wake.clone());
        ui.changed();
    }
}

fn view_state(ui: &Ui) -> Option<&super::super::ViewState> {
    match &ui.entries[ui.active].saved {
        Tab::Workspace(saved) => Some(&saved.view),
        Tab::Blank | Tab::SideCar(_) => None,
    }
}

pub fn files_tab(s: &State) -> bool {
    right_panel_tab(s) == RightPanelTab::Files
}

#[cfg(any(test, all(feature = "test-support", not(target_arch = "wasm32"))))]
pub fn set_files_tab(s: &mut State, files: bool) {
    set_right_panel_tab(
        s,
        if files {
            RightPanelTab::Files
        } else {
            RightPanelTab::Status
        },
    );
}

pub(crate) fn right_panel_tab(s: &State) -> RightPanelTab {
    let Some(ui) = s.workspace.as_ref() else {
        // Without a workspace tab manager (shell gallery / direct-chat fixtures),
        // tab switches cannot persist and no workspace Git/Files owner is mounted.
        return RightPanelTab::Status;
    };
    let saved = view_state(ui)
        .map(|view| view.right_panel)
        .unwrap_or_default();
    if saved == RightPanelTab::Missions && !mission_supported(s) {
        RightPanelTab::Files
    } else {
        saved
    }
}

pub(crate) fn set_right_panel_tab(s: &mut State, tab: RightPanelTab) {
    let Some(ui) = &mut s.workspace else { return };
    if let Tab::Workspace(saved) = &mut ui.entries[ui.active].saved
        && saved.view.right_panel != tab
    {
        saved.view.right_panel = tab;
        if tab == RightPanelTab::Files {
            saved.view.files_mode.get_or_insert("workspace");
        }
        ui.changed();
    }
}

pub(crate) fn mission_supported(s: &State) -> bool {
    mission_owner(s).is_some_and(missions::Panel::supported)
}

pub(crate) fn missions_composing(s: &State) -> bool {
    mission_owner(s).is_some_and(missions::Panel::is_composing)
}

pub(crate) fn mission_panel(s: &State, touch: bool) -> El {
    let Some(ui) = s.workspace.as_ref() else {
        return rune::el();
    };
    let entry = &ui.entries[ui.active];
    entry.missions.as_ref().map_or_else(rune::el, |panel| {
        let mut action_items = Vec::new();
        if let Some(el) = missions::controls(panel, &ui.mission_lifecycle, &entry.key, control) {
            action_items.push(el);
        }
        if let Some(el) = missions::recovery_controls(
            panel,
            &ui.mission_lifecycle,
            &ui.mission_recovery,
            &entry.key,
            recover,
        ) {
            action_items.push(el);
        }
        if let Some(el) = missions::briefing_controls(
            panel,
            &ui.mission_briefing,
            &entry.key,
            briefing_act,
            open_mission_conversation,
        ) {
            action_items.push(el);
        }
        let actions = (!action_items.is_empty()).then(|| {
            action_items
                .into_iter()
                .fold(rune::col().full_width(), |col, child| col.child(child))
        });
        let prefs = s.settings.shared.borrow();
        let model_prefs = (
            prefs.saved(codenomad_client::settings::Owner::Config),
            prefs.saved(codenomad_client::settings::Owner::State),
        );
        missions::panel_body_with_model_prefs(
            panel,
            mission_edit,
            actions,
            Some(std::rc::Rc::new(open_mission_conversation)),
            Some(std::rc::Rc::new(open_mission_question)),
            touch,
            on_mission_reader_open,
            model_prefs,
        )
    })
}

pub(crate) fn mission_has_reader(s: &State) -> bool {
    !crate::shell::launcher_replaces_project(s)
        && mission_owner(s).is_some_and(missions::Panel::has_reader)
}

pub(crate) fn close_mission_reader(s: &mut State) -> Option<String> {
    if let Some(ui) = &mut s.workspace
        && let Some(panel) = &mut ui.entries[ui.active].missions
    {
        return panel.close_reader();
    }
    None
}

pub(crate) fn restore_mission_reader_focus(s: &State, back: Option<String>, tx: &mut rune::Tx) {
    let visible =
        crate::shell::right_panel_visible(s) && right_panel_tab(s) == RightPanelTab::Missions;
    let mounted = visible
        && back
            .as_deref()
            .is_some_and(|key| mission_owner(s).is_some_and(|panel| panel.has_eye_trigger(key)));
    let target = if mounted {
        back.unwrap_or_else(|| "right-panel-toggle".into())
    } else {
        "right-panel-toggle".into()
    };
    if let Some(task_id) = target.strip_prefix("mission-task-select-") {
        tx.scroll_into_view(format!("mission-task-{task_id}"));
        tx.focus_when_shown(target, tx.focus_visible());
    } else {
        tx.focus(target, tx.focus_visible());
    }
}

pub(crate) fn mission_reader(s: &State) -> El {
    if !mission_has_reader(s) {
        return rune::el();
    }
    let Some(panel) = mission_owner(s) else {
        return rune::el();
    };
    missions::reader_view_with_open(
        panel,
        mission_reader_owner,
        Some(std::rc::Rc::new(open_mission_conversation)),
        |s: &mut State, tx| {
            let back = close_mission_reader(s);
            if s.screen.is_launcher() {
                tx.instant();
            } else {
                crate::chat::reading::restore_position(s, tx);
            }
            restore_mission_reader_focus(s, back, tx);
        },
    )
}

fn mission_reader_owner(s: &mut State) -> Option<&mut missions::Panel> {
    if crate::shell::launcher_replaces_project(s) {
        return None;
    }
    let ui = s.workspace.as_mut()?;
    ui.entries[ui.active].missions.as_mut()
}

fn on_mission_reader_open(s: &mut State, tx: &mut rune::Tx) {
    s.notifications.supersede_navigation();
    let _ = s.shell.close_floating(tx);
    crate::git::close_preview(s);
    if let Some(files) = &mut s.files {
        files.close_reader();
    }
}

/// Whether a one-time Mission's delete confirmation shows in the visible Missions panel.
pub(crate) fn mission_delete_open(s: &State) -> bool {
    crate::shell::right_panel_visible(s)
        && crate::shell::right_panel_shown_tab(s) == RightPanelTab::Missions
        && s.workspace.as_ref().is_some_and(|ui| {
            ui.entries[ui.active]
                .missions
                .as_ref()
                .is_some_and(|panel| panel.deleting())
        })
}

pub(crate) fn mission_confirmation(s: &State) -> Option<El> {
    if !crate::shell::right_panel_visible(s)
        || crate::shell::right_panel_shown_tab(s) != RightPanelTab::Missions
    {
        return None;
    }
    let ui = s.workspace.as_ref()?;
    let entry = &ui.entries[ui.active];
    let panel = entry.missions.as_ref()?;
    if let Some((source, _)) = panel.control_source(&entry.key)
        && ui
            .mission_lifecycle
            .confirmation
            .as_ref()
            .is_some_and(|(key, _)| key == &source)
    {
        return missions::confirmation(&ui.mission_lifecycle, control);
    }
    if let Some((key, header)) = panel.briefing_source()
        && header.accepts_coordinator_message()
        && ui
            .mission_briefing
            .confirmation
            .as_ref()
            .is_some_and(|(occ, expected)| occ == &entry.key && expected == &key)
    {
        return missions::briefing_confirmation(&ui.mission_briefing, briefing_act);
    }
    if let Some(dialog) = missions::mission_delete_confirmation(
        panel,
        decide_mission_delete,
        toggle_mission_delete_dont_ask,
    ) {
        return Some(dialog);
    }
    if let Some(dialog) = missions::calendar_delete_confirmation(panel, confirm_calendar_delete) {
        return Some(dialog);
    }
    None
}

fn active_missions(s: &mut State) -> Option<&mut missions::Panel> {
    if !crate::shell::right_panel_visible(s) || right_panel_tab(s) != RightPanelTab::Missions {
        return None;
    }
    let ui = s.workspace.as_mut()?;
    ui.entries[ui.active].missions.as_mut()
}

fn decide_mission_delete(s: &mut State, accept: bool, tx: &mut rune::Tx) {
    let Some(panel) = active_missions(s) else {
        return;
    };
    let stop_asking = accept && panel.delete_dont_ask();
    panel.decide_delete(accept);
    if stop_asking {
        crate::settings::stop_confirming_mission_delete(s);
    }
    if !accept {
        tx.return_focus("mission-toolbar-delete", tx.focus_visible());
    }
    tx.instant();
}

fn toggle_mission_delete_dont_ask(s: &mut State) {
    if let Some(panel) = active_missions(s) {
        panel.toggle_delete_dont_ask();
    }
}

fn confirm_calendar_delete(s: &mut State, accept: bool, tx: &mut rune::Tx) {
    if !crate::shell::right_panel_visible(s) || right_panel_tab(s) != RightPanelTab::Missions {
        return;
    }
    if let Some(ui) = &mut s.workspace
        && let Some(panel) = &mut ui.entries[ui.active].missions
    {
        panel.confirm_calendar_delete(accept);
        tx.instant();
    }
}

fn control(s: &mut State, source: &missions::Source, gesture: missions::Gesture) {
    if !crate::shell::right_panel_visible(s) || right_panel_tab(s) != RightPanelTab::Missions {
        return;
    }
    let Some(ui) = &mut s.workspace else {
        return;
    };
    let entry = &mut ui.entries[ui.active];
    if let Some(panel) = &mut entry.missions {
        panel.control(&entry.key, &mut ui.mission_lifecycle, source, gesture);
        if ui.mission_lifecycle.confirmation.is_some() {
            ui.mission_briefing.confirmation = None;
        }
    }
}

fn briefing_act(
    s: &mut State,
    occurrence: &str,
    key: &missions::BriefingKey,
    gesture: missions::BriefingGesture,
) {
    if !crate::shell::right_panel_visible(s) || right_panel_tab(s) != RightPanelTab::Missions {
        return;
    }
    let launcher_conn = s
        .screen
        .launcher()
        .filter(|l| !l.authentication_required)
        .and_then(|l| l.connection.clone());
    let locale = crate::settings::app_locale(s);
    let Some(ui) = &mut s.workspace else {
        return;
    };
    let entry = &ui.entries[ui.active];
    if entry.key != occurrence {
        return;
    }
    if let Some(binding) = &entry.binding
        && launcher_conn
            .as_ref()
            .is_some_and(|conn| !binding.client.same_connection(&conn.client))
    {
        return;
    }
    if let Some(panel) = &entry.missions {
        panel.briefing_act(occurrence, &mut ui.mission_briefing, key, locale, gesture);
        if ui.mission_briefing.confirmation.is_some() {
            ui.mission_lifecycle.confirmation = None;
        }
    }
}

fn recover(
    s: &mut State,
    source: &missions::Source,
    target: &codenomad_client::missions::RecoveryTarget,
    revision: u64,
) {
    if !crate::shell::right_panel_visible(s) || right_panel_tab(s) != RightPanelTab::Missions {
        return;
    }
    let Some(connection) = s
        .screen
        .launcher()
        .filter(|launcher| !launcher.authentication_required)
        .and_then(|launcher| launcher.connection.as_ref())
    else {
        return;
    };
    let Some(ui) = &mut s.workspace else { return };
    let entry = &mut ui.entries[ui.active];
    if let Some(panel) = &entry.missions
        && entry.binding.as_ref().is_some_and(|binding| {
            panel.matches(binding) && binding.client.same_connection(&connection.client)
        })
    {
        panel.recover(
            &entry.key,
            &ui.mission_lifecycle,
            &mut ui.mission_recovery,
            source,
            target,
            revision,
        );
    }
}

fn open_mission_conversation(s: &mut State, session_id: String, tx: &mut rune::Tx) {
    open_mission_target(s, session_id, None, tx);
}

fn open_mission_question(
    s: &mut State,
    question: codenomad_client::missions::RequestIdentity,
    tx: &mut rune::Tx,
) {
    open_mission_target(s, question.session_id.clone(), Some(question), tx);
}

fn open_mission_target(
    s: &mut State,
    session_id: String,
    question: Option<codenomad_client::missions::RequestIdentity>,
    tx: &mut rune::Tx,
) {
    let reader_open = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.get(ui.active))
        .and_then(|entry| entry.missions.as_ref())
        .is_some_and(|panel| panel.has_reader());
    let panel_open =
        crate::shell::right_panel_visible(s) && right_panel_tab(s) == RightPanelTab::Missions;
    if (!panel_open && !reader_open) || !codenomad_client::history::valid_id(&session_id) {
        return;
    }
    if s.files
        .as_ref()
        .is_some_and(|files| files.document.confirmation().is_some())
    {
        return;
    }
    let Some((binding, project_id, owned_target, panel_epoch)) =
        s.workspace.as_ref().and_then(|ui| {
            let entry = &ui.entries[ui.active];
            let panel = entry.missions.as_ref()?;
            let owned = question.as_ref().map_or_else(
                || panel.owns_conversation_target(&session_id),
                |question| panel.matches_active_question(question),
            );
            Some((
                entry.binding.as_ref()?,
                entry.project.as_ref()?.id.as_str(),
                owned,
                panel.navigation_epoch(),
            ))
        })
    else {
        return;
    };
    if !owned_target {
        return;
    }
    let Some(launcher) = s.screen.launcher() else {
        return;
    };
    if launcher.authentication_required
        || launcher
            .connection
            .as_ref()
            .is_none_or(|conn| !binding.client.same_connection(&conn.client))
        || launcher
            .project
            .as_ref()
            .is_none_or(|project| project.id != project_id)
    {
        return;
    }
    let already_active = !s.screen.is_launcher()
        && crate::workspace::active_session(s) == Some(session_id.as_str())
        && s.phase != crate::Phase::Failed;
    let can_switch = !already_active
        && !launcher.pending
        && (crate::launcher::can_rebind_session(s, &session_id)
            || crate::launcher::can_open_child_session(s));
    if !already_active && !can_switch {
        return;
    }
    // Dismiss active previews/drawers immediately only when revealing the already-bound session;
    // switching sessions lets `bind_at` replace them once the target resolves.
    if already_active {
        crate::git::close_preview(s);
        if let Some(files) = &mut s.files {
            files.close_reader();
        }
        if close_mission_reader(s).is_some() {
            crate::chat::reading::restore_position(s, tx);
        }
        s.shell.close_floating(tx);
    }
    crate::launcher::choose_mission_conversation(s, session_id, Some(panel_epoch), question, tx);
    tx.instant();
}

pub(crate) fn mission_navigation_still_valid(
    s: &State,
    epoch: (u64, u64),
    session_id: &str,
    question: Option<&codenomad_client::missions::RequestIdentity>,
) -> bool {
    let Some(panel) = mission_owner(s) else {
        return false;
    };
    let panel_open =
        crate::shell::right_panel_visible(s) && right_panel_tab(s) == RightPanelTab::Missions;
    (panel_open || panel.has_reader())
        && panel.navigation_epoch() == epoch
        && question.map_or_else(
            || panel.matches_active_conversation_target(session_id),
            |question| panel.matches_active_question(question),
        )
}

fn mission_owner(s: &State) -> Option<&missions::Panel> {
    let ui = s.workspace.as_ref()?;
    ui.entries[ui.active].missions.as_ref()
}

fn mission_edit(s: &mut State) -> (Option<&mut missions::Panel>, &mut TextEdit) {
    let visible =
        crate::shell::right_panel_visible(s) && right_panel_tab(s) == RightPanelTab::Missions;
    let panel = s.workspace.as_mut().and_then(|ui| {
        visible
            .then(|| &mut ui.entries[ui.active])
            .and_then(|entry| entry.missions.as_mut())
    });
    (panel, &mut s.rejected_edit)
}

pub(super) fn poll_missions(
    ui: &mut Ui,
    s: &State,
    tx: &mut rune::Tx,
) -> (bool, Vec<crate::backend::Backend>) {
    let finished = ui.mission_lifecycle.poll();
    let mut changed = ui.mission_lifecycle.take_deletion_settled() || !finished.is_empty();
    let mut auth_expired = Vec::new();
    let mut selection_changed = false;
    let mounted = crate::shell::right_panel_visible(s);
    let replaced = crate::shell::launcher_replaces_project(s);
    let current = &ui.entries[ui.active];
    let active_session = current
        .binding
        .as_ref()
        .map(|backend| backend.session.clone());
    let task_seen_scope = match &current.saved {
        Tab::Workspace(saved) => Some(super::ProjectScope::from_workspace(saved)),
        _ => None,
    };
    let task_seen_key = task_seen_scope.as_ref().map(|scope| {
        let folder = codenomad_client::server_path_comparison_key(&scope.folder)
            .unwrap_or_else(|| scope.folder.as_str().into());
        let scope = serde_json::json!([scope.backend_id, scope.server_id, folder]).to_string();
        codenomad_client::missions::content_digest(&scope)
    });
    if ui.mission_task_seen.is_none()
        && (mounted
            || current
                .missions
                .as_ref()
                .is_some_and(|panel| panel.has_reader()))
        && let Some(store) = ui.persistence_store()
    {
        ui.mission_task_seen = Some(store.mission_task_seen());
    }
    let legacy_key = task_seen_scope.as_ref().map(|scope| {
        let folder =
            if scope.folder.as_bytes().get(1) == Some(&b':') || scope.folder.starts_with("\\\\") {
                std::borrow::Cow::Owned(scope.folder.replace('\\', "/").to_lowercase())
            } else {
                std::borrow::Cow::Borrowed(scope.folder.as_str())
            };
        let folder = if folder.ends_with('/') {
            folder
        } else {
            format!("{folder}/").into()
        };
        let scope = serde_json::json!([scope.backend_id, scope.server_id, folder]).to_string();
        codenomad_client::missions::content_digest(&scope)
    });
    let mut shared_task_seen = task_seen_key
        .as_ref()
        .and_then(|key| {
            let projects = ui.mission_task_seen.as_ref()?;
            Some(missions::task_seen::read_project(
                projects,
                key,
                legacy_key.as_deref(),
            ))
        })
        .unwrap_or_default();
    let mut task_seen_changes = Vec::new();
    let current_source = (mounted
        && matches!(&current.saved, Tab::Workspace(saved)
        if saved.view.right_panel == RightPanelTab::Missions))
    .then(|| {
        current
            .missions
            .as_ref()?
            .control_source(&current.key)
            .map(|(key, _)| key)
    })
    .flatten();
    let (recovery_done, refresh_recovery) = ui.mission_recovery.poll(current_source.as_ref());
    changed |= recovery_done;
    ui.mission_lifecycle
        .retain_checks_for(current_source.as_ref());
    if ui
        .mission_lifecycle
        .confirmation
        .as_ref()
        .is_some_and(|(source, _)| current_source.as_ref() != Some(source))
    {
        ui.mission_lifecycle.confirmation = None;
        changed = true;
    }
    let brief_host = crate::settings::bound_backend(s);
    let confirm_delete = crate::settings::confirm_mission_delete(s);
    for (index, entry) in ui.entries.iter_mut().enumerate() {
        if index != ui.active {
            if let Some(panel) = &mut entry.missions {
                panel.suspend();
            }
            continue;
        }
        let target =
            entry
                .binding
                .as_ref()
                .zip(entry.project.as_ref())
                .and_then(|(backend, project)| {
                    let mut backend = backend.clone();
                    backend.workspace.clone_from(&project.id);
                    (!backend.workspace.is_empty()).then_some(backend)
                });
        let Some(backend) = target else {
            changed |= entry.missions.take().is_some();
            ui.mission_lifecycle.retain_checks_for(None);
            ui.mission_lifecycle.confirmation = None;
            continue;
        };
        let Tab::Workspace(saved) = &mut entry.saved else {
            continue;
        };
        if entry
            .missions
            .as_ref()
            .is_none_or(|panel| !panel.matches(&backend))
        {
            ui.mission_lifecycle.retain_checks_for(None);
            ui.mission_lifecycle.confirmation = None;
            if let Some(existing) = entry
                .missions
                .as_mut()
                .filter(|panel| panel.same_workspace(&backend))
            {
                existing.rebind(backend);
            } else {
                let mut panel =
                    missions::Panel::new(backend, None, s.reads.clone(), s.wake.clone())
                        .with_lifecycle(&ui.mission_lifecycle, &entry.key);
                panel.selected.clone_from(&saved.view.selected_mission);
                #[cfg(not(test))]
                panel.seed_solid_task_seen_scope(match saved.backend_id.as_deref() {
                    None | Some("local") => saved.folder.clone(),
                    Some(backend) => format!("{backend}~{}", saved.folder),
                });
                entry.missions = Some(panel);
            }
            changed = true;
        }
        if let Some(panel) = &mut entry.missions {
            panel.bind_brief_host(brief_host.as_ref());
            panel.confirm_delete = confirm_delete;
            use codenomad_client::missions::ActorState;
            let mut session_states: std::collections::HashMap<_, _> = entry
                .idle_markers
                .mission_working_sessions()
                .map(|id| (id.to_owned(), ActorState::Running))
                .collect();
            for (id, is_perm) in entry.idle_markers.mission_pending_sessions() {
                session_states.insert(
                    id.to_owned(),
                    if is_perm {
                        ActorState::Permission
                    } else {
                        ActorState::Form
                    },
                );
            }
            if let Some(agent) = &s.agent {
                let fallback = active_session
                    .as_deref()
                    .unwrap_or_else(|| agent.session_id());
                for f in &agent.forms {
                    if matches!(f.owner, crate::agent_api::FormOwner::Global(_)) {
                        continue;
                    }
                    let sid = f.owner.session_id(fallback);
                    if !sid.is_empty() {
                        session_states.insert(sid.to_owned(), ActorState::Form);
                    }
                }
                for p in &agent.permissions {
                    let sid = p.target_session(fallback);
                    if !sid.is_empty() {
                        session_states.insert(sid.to_owned(), ActorState::Permission);
                    }
                }
            }
            changed |= panel.session_activity(session_states);
            changed |= panel.sync_task_seen(&mut shared_task_seen, &mut task_seen_changes);
            if replaced {
                panel.suspend();
                continue;
            }
            let visible = mounted && saved.view.right_panel == RightPanelTab::Missions;
            if visible && refresh_recovery {
                panel.refresh();
            }
            if !visible {
                panel.show(false);
            }
            if crate::shell::panel_reads_deferred(s) && !panel.has_reader() {
                if !mounted {
                    panel.cancel_probe();
                }
                continue;
            }
            if mounted {
                panel.probe();
            } else {
                panel.cancel_probe();
            }
            if visible || panel.has_reader() {
                panel.refresh_when_due(ui.clock, tx);
            }
            changed |= panel.poll();
            changed |= panel.sync_task_seen(&mut shared_task_seen, &mut task_seen_changes);
            let mut reader_auth_expired = false;
            if let Some(expired) = panel.take_reader_auth_expired() {
                reader_auth_expired = true;
                auth_expired.push(expired);
            }
            if let Some(text) = panel.take_reader_copy()
                && !reader_auth_expired
                && panel.has_reader()
            {
                tx.copy(text);
            }
            if panel.take_reader_focus_close() && panel.has_reader() {
                tx.focus("mission-reader-close", tx.focus_visible());
            }
            if !reader_auth_expired {
                panel.show(panel.supported() && visible);
                if panel.supported() && visible {
                    panel.settle_controls(&entry.key, &mut ui.mission_lifecycle, &finished);
                }
            }
            if saved.view.selected_mission != panel.selected {
                saved.view.selected_mission.clone_from(&panel.selected);
                selection_changed = true;
            }
        }
    }
    if let Some(key) = task_seen_key
        && let Some(baseline) = shared_task_seen.baseline()
        && !task_seen_changes.is_empty()
    {
        let store = ui.persistence_store();
        let projects = ui.mission_task_seen.get_or_insert_with(Default::default);
        if let Some(legacy) = &legacy_key
            && legacy != &key
        {
            projects.remove(legacy);
        }
        missions::task_seen::store_project(projects, key.clone(), shared_task_seen);
        if let Some(store) = store {
            let save = store.save_mission_task_seen(missions::task_seen::SeenWrite {
                key,
                legacy_key,
                baseline,
                changes: task_seen_changes,
            });
            crate::platform::spawn(async move {
                let _ = save.await;
            });
        }
    }
    let active_entry = &ui.entries[ui.active];
    let active_briefing = (auth_expired.is_empty()
        && mounted
        && matches!(&active_entry.saved, Tab::Workspace(saved)
            if saved.view.right_panel == RightPanelTab::Missions))
    .then(|| {
        let panel = active_entry.missions.as_ref().filter(|p| p.supported())?;
        let (key, header) = panel.briefing_source()?;
        Some((active_entry.key.as_str(), key, header, panel))
    })
    .flatten();
    changed |=
        ui.mission_briefing
            .reconcile(active_briefing.as_ref().map(|(occ, key, header, panel)| {
                missions::ActiveBriefing {
                    occurrence: occ,
                    key,
                    header,
                    backend: panel.briefing_backend(),
                    wake: panel.briefing_wake(),
                    failed: panel.detail_failed(),
                }
            }));
    changed |= ui.mission_briefing.poll();
    if selection_changed {
        ui.changed();
    }
    auth_expired.extend(ui.mission_briefing.take_auth_expired());
    (changed, auth_expired)
}

pub(super) fn drain_mission_goal_errors(s: &mut State) -> bool {
    let errors: Vec<_> = s
        .workspace
        .as_mut()
        .into_iter()
        .flat_map(|ui| ui.entries.iter_mut())
        .filter_map(|entry| entry.missions.as_mut())
        .flat_map(missions::Panel::take_goal_errors)
        .collect();
    let mut changed = false;
    for (backend, message) in errors {
        crate::shell::notifications::emit_from(
            s,
            backend,
            crate::shell::notifications::Category::Sessions,
            message,
            true,
        );
        changed = true;
    }
    changed
}

pub(crate) fn suspend_mission_briefing(s: &mut State) {
    if let Some(ui) = &mut s.workspace {
        ui.mission_briefing.suspend();
    }
}

pub(crate) fn suspend_missions(s: &mut State) {
    if let Some(ui) = &mut s.workspace {
        ui.mission_lifecycle.confirmation = None;
        ui.mission_lifecycle.retain_checks_for(None);
        ui.mission_briefing.suspend();
        if let Some(panel) = &mut ui.entries[ui.active].missions {
            panel.suspend();
        }
    }
}

pub(crate) fn mission_event(s: &mut State, event: Option<&WorkspaceEvent>) {
    // Open-conversation WorkspaceEvents flow through here (from `chat/events.rs`) before any
    // Missions visibility early return; keep worktree dialogs synchronized in conversation view too.
    match event {
        Some(
            WorkspaceEvent::WorktreesChanged { workspace_id }
            | WorkspaceEvent::NativeStreamStatus {
                workspace_id,
                connected: true,
            },
        ) => {
            crate::shell::worktree_dialogs::on_worktrees_changed(s, workspace_id);
        }
        None => {
            if let Some(workspace_id) = s
                .workspace
                .as_ref()
                .and_then(|ui| ui.entries[ui.active].project.as_ref())
                .map(|project| project.id.clone())
            {
                crate::shell::worktree_dialogs::on_worktrees_changed(s, &workspace_id);
            }
        }
        _ => {}
    }
    if let Some(ui) = &mut s.workspace {
        let active_workspace = ui.entries[ui.active]
            .project
            .as_ref()
            .map(|project| project.id.as_str());
        let reconnected = match event {
            None => true,
            Some(WorkspaceEvent::MissionsReconnected { workspace_id }) => {
                active_workspace == Some(workspace_id.as_str())
            }
            _ => false,
        };
        if reconnected {
            ui.mission_briefing.suspend();
        }
    }
    // No observer may grant demand; the real mounted occurrence owns it.
    if !(crate::shell::right_panel_visible(s) && right_panel_tab(s) == RightPanelTab::Missions)
        && !mission_has_reader(s)
    {
        return;
    }
    let Some(ui) = &mut s.workspace else { return };
    let entry = &mut ui.entries[ui.active];
    let Some((panel, project)) = entry.missions.as_mut().zip(entry.project.as_ref()) else {
        return;
    };
    match event {
        Some(WorkspaceEvent::MissionChanged {
            workspace_id,
            mission_id,
            revision,
        }) if workspace_id == &project.id => {
            panel.invalidate(Some((mission_id, *revision)), ui.clock);
        }
        Some(WorkspaceEvent::MissionsReconnected { workspace_id })
            if workspace_id == &project.id =>
        {
            panel.invalidate(None, ui.clock);
        }
        Some(WorkspaceEvent::MissionActivityChanged {
            workspace_id,
            session_id,
            settled_request,
        }) if workspace_id == &project.id => {
            if let Some(request) = settled_request {
                panel.settle_question(request);
            }
            panel.activity_changed(ui.clock, session_id.as_deref());
        }
        Some(WorkspaceEvent::SessionMoved { workspace_id, .. }) if workspace_id == &project.id => {
            panel.activity_changed(ui.clock, None);
        }
        Some(WorkspaceEvent::SessionGoalChanged {
            workspace_id,
            session_id,
            snapshot,
        }) if workspace_id == &project.id => {
            panel.on_goal_changed(workspace_id, session_id, snapshot);
        }
        None => panel.invalidate(None, ui.clock),
        _ => {}
    }
}

pub(crate) fn event_workspace_id(event: &WorkspaceEvent) -> Option<&str> {
    match event {
        WorkspaceEvent::NativeFilesystemChanged { workspace_id }
        | WorkspaceEvent::FilesChanged { workspace_id, .. }
        | WorkspaceEvent::WorktreesChanged { workspace_id }
        | WorkspaceEvent::SessionMoved { workspace_id, .. }
        | WorkspaceEvent::SessionGoalChanged { workspace_id, .. }
        | WorkspaceEvent::ServicesConfigChanged { workspace_id }
        | WorkspaceEvent::ShellExited { workspace_id }
        | WorkspaceEvent::IntegrationsChanged { workspace_id, .. }
        | WorkspaceEvent::NativeStreamStatus { workspace_id, .. }
        | WorkspaceEvent::Stopped { workspace_id, .. } => Some(workspace_id.as_str()),
        WorkspaceEvent::PluginsChanged { workspace_id, .. }
        | WorkspaceEvent::McpStatusChanged { workspace_id } => workspace_id.as_deref(),
        _ => None,
    }
}

fn catalogue_scope(s: &State) -> Option<(String, Option<String>)> {
    let launcher = s.screen.launcher()?;
    let selected = launcher.saved_server.as_ref()?;
    Some((selected.profile.id.clone(), launcher.server_id.clone()))
}

fn same_catalogue(entry: &super::Entry, scope: &Option<(String, Option<String>)>) -> bool {
    match (entry.selected_server.as_ref(), scope) {
        (None, None) => true,
        (Some(selected), Some((id, server))) => {
            &selected.profile.id == id
                && matches!(&entry.saved, super::Tab::Workspace(saved) if &saved.server_id == server)
        }
        _ => false,
    }
}

pub(crate) fn deliver_detached_events(s: &mut State, events: &[WorkspaceEvent]) -> bool {
    if events.is_empty() {
        return false;
    }
    let mut delivered = false;
    let active_detached = s.screen.is_launcher() && s.incoming.is_none();
    for event in events {
        if matches!(event, WorkspaceEvent::IntegrationCatalogChanged { .. }) {
            if active_detached {
                s.status_services.event(event);
                delivered = true;
            }
            continue;
        }
        if matches!(event, WorkspaceEvent::UiPreferencesChanged) {
            if active_detached && s.git.owner.is_some() {
                crate::git::event(s, event);
                delivered = true;
            }
            continue;
        }
        let Some(target) = event_workspace_id(event) else {
            continue;
        };
        if active_detached || matches!(event, WorkspaceEvent::Stopped { .. }) {
            if s.git
                .owner
                .as_ref()
                .is_some_and(|git| git.workspace_id() == target)
            {
                if let WorkspaceEvent::NativeStreamStatus {
                    workspace_id,
                    connected: true,
                } = event
                {
                    crate::git::event(
                        s,
                        &WorkspaceEvent::WorktreesChanged {
                            workspace_id: workspace_id.clone(),
                        },
                    );
                    crate::shell::worktree_dialogs::on_worktrees_changed(s, workspace_id);
                    delivered = true;
                } else if !matches!(event, WorkspaceEvent::NativeStreamStatus { .. }) {
                    crate::git::event(s, event);
                    if let WorkspaceEvent::WorktreesChanged { workspace_id } = event {
                        crate::shell::worktree_dialogs::on_worktrees_changed(s, workspace_id);
                    }
                    delivered = true;
                }
            }
            if let Some(files) = &mut s.files
                && files.workspace_id() == target
            {
                files.event(event.clone());
                delivered = true;
            }
            if s.status_services.workspace_id() == Some(target) {
                s.status_services.event(event);
                delivered = true;
            }
            if let WorkspaceEvent::SessionGoalChanged {
                workspace_id,
                session_id,
                snapshot,
            } = event
                && let Some(ui) = &mut s.workspace
                && ui.entries[ui.active]
                    .project
                    .as_ref()
                    .is_some_and(|project| project.id == *workspace_id)
                && let Some(panel) = &mut ui.entries[ui.active].missions
            {
                panel.on_goal_changed(workspace_id, session_id, snapshot);
                delivered = true;
            }
            if matches!(event, WorkspaceEvent::Stopped { .. })
                && let Some(agent) = &mut s.agent
            {
                delivered |= agent.workspace_stopped(target);
            }
        }
    }
    let scope = catalogue_scope(s);
    if let Some(ui) = &mut s.workspace {
        for (index, entry) in ui.entries.iter_mut().enumerate() {
            if index == ui.active || !same_catalogue(entry, &scope) {
                continue;
            }
            if let Some(cache) = entry.cache.as_mut() {
                for event in events {
                    delivered |= cache.deliver_detached_event(event);
                }
            } else if entry.background_only {
                let stopped_here = events.iter().any(|event| {
                    matches!(
                        event,
                        WorkspaceEvent::Stopped { workspace_id, .. }
                            if entry.project.as_ref().is_some_and(|p| p.id == *workspace_id)
                    )
                });
                if stopped_here {
                    entry.project = None;
                    entry.binding = None;
                    entry.background_only = false;
                    entry.idle_markers.clear();
                    delivered = true;
                }
            }
        }
    }
    delivered
}

pub(crate) fn has_detached_panels(s: &State) -> bool {
    let active = s.screen.is_launcher()
        && s.incoming.is_none()
        && (s.git.owner.is_some()
            || s.files.is_some()
            || s.status_services.workspace_id().is_some());
    let scope = catalogue_scope(s);
    active
        || s.workspace.as_ref().is_some_and(|ui| {
            ui.entries.iter().enumerate().any(|(index, entry)| {
                index != ui.active
                    && same_catalogue(entry, &scope)
                    && entry
                        .cache
                        .as_ref()
                        .is_some_and(super::Cache::has_detached_panels)
            })
        })
}

pub(crate) fn detached_workspace_ids(s: &State) -> std::collections::HashSet<String> {
    let mut ids = std::collections::HashSet::new();
    if s.screen.is_launcher() && s.incoming.is_none() {
        if let Some(git) = &s.git.owner {
            ids.insert(git.workspace_id().to_owned());
        }
        if let Some(files) = &s.files {
            ids.insert(files.workspace_id().to_owned());
        }
        if let Some(id) = s.status_services.workspace_id() {
            ids.insert(id.to_owned());
        }
    }
    let scope = catalogue_scope(s);
    if let Some(ui) = &s.workspace {
        for (index, entry) in ui.entries.iter().enumerate() {
            if index == ui.active || !same_catalogue(entry, &scope) {
                continue;
            }
            if let Some(cache) = entry.cache.as_ref() {
                cache.collect_detached_workspace_ids(&mut ids);
            }
        }
    }
    ids
}

pub(crate) fn has_unopened_detached_panels(
    s: &State,
    opened_after: &std::collections::HashSet<String>,
) -> bool {
    detached_workspace_ids(s)
        .iter()
        .any(|id| !opened_after.contains(id))
}

pub(crate) fn stop_unlisted_detached(
    s: &mut State,
    live: &std::collections::HashSet<&str>,
) -> bool {
    let mut changed = false;
    if s.screen.is_launcher() && s.incoming.is_none() {
        if let Some(workspace_id) = s
            .git
            .owner
            .as_ref()
            .map(|git| git.workspace_id().to_owned())
            .filter(|id| !live.contains(id.as_str()))
        {
            crate::git::event(
                s,
                &WorkspaceEvent::Stopped {
                    workspace_id,
                    deleted: false,
                    temporary_retained: false,
                },
            );
            changed = true;
        }
        if let Some(files) = &mut s.files {
            let workspace_id = files.workspace_id().to_owned();
            if !live.contains(workspace_id.as_str()) {
                files.event(WorkspaceEvent::Stopped {
                    workspace_id,
                    deleted: false,
                    temporary_retained: false,
                });
                changed = true;
            }
        }
        if let Some(workspace_id) = s.status_services.workspace_id().map(str::to_owned)
            && !live.contains(workspace_id.as_str())
        {
            s.status_services.event(&WorkspaceEvent::Stopped {
                workspace_id,
                deleted: false,
                temporary_retained: false,
            });
            changed = true;
        }
    }
    let scope = catalogue_scope(s);
    if let Some(ui) = &mut s.workspace {
        for (index, entry) in ui.entries.iter_mut().enumerate() {
            if index == ui.active || !same_catalogue(entry, &scope) {
                continue;
            }
            if let Some(cache) = entry.cache.as_mut() {
                changed |= cache.stop_unlisted_detached(live);
            } else if entry.background_only
                && entry
                    .project
                    .as_ref()
                    .is_some_and(|project| !live.contains(project.id.as_str()))
            {
                entry.project = None;
                entry.binding = None;
                entry.background_only = false;
                entry.background_restore_attempted = None;
                entry.idle_markers.clear();
                changed = true;
            }
        }
    }
    changed
}

pub(crate) fn reconcile_detached_online(
    s: &mut State,
    opened_after: &std::collections::HashSet<String>,
    live: Option<&std::collections::HashSet<&str>>,
) -> bool {
    let mut changed = false;
    if s.screen.is_launcher() && s.incoming.is_none() {
        if let Some(workspace_id) = s
            .git
            .owner
            .as_ref()
            .map(|git| git.workspace_id().to_owned())
        {
            match live {
                Some(live)
                    if !opened_after.contains(workspace_id.as_str())
                        && !live.contains(workspace_id.as_str()) =>
                {
                    crate::git::event(
                        s,
                        &WorkspaceEvent::Stopped {
                            workspace_id,
                            deleted: false,
                            temporary_retained: false,
                        },
                    );
                    changed = true;
                }
                Some(_) => {
                    crate::git::online(s, true);
                    changed = true;
                }
                None if opened_after.contains(workspace_id.as_str()) => {
                    crate::git::online(s, true);
                    changed = true;
                }
                None => {}
            }
        }
        if let Some(files) = &mut s.files {
            let workspace_id = files.workspace_id().to_owned();
            match live {
                Some(live)
                    if !opened_after.contains(workspace_id.as_str())
                        && !live.contains(workspace_id.as_str()) =>
                {
                    files.event(WorkspaceEvent::Stopped {
                        workspace_id,
                        deleted: false,
                        temporary_retained: false,
                    });
                    changed = true;
                }
                Some(_) => {
                    files.online(true);
                    changed = true;
                }
                None if opened_after.contains(workspace_id.as_str()) => {
                    files.online(true);
                    changed = true;
                }
                None => {}
            }
        }
        if let Some(workspace_id) = s.status_services.workspace_id().map(str::to_owned) {
            match live {
                Some(live)
                    if !opened_after.contains(workspace_id.as_str())
                        && !live.contains(workspace_id.as_str()) =>
                {
                    s.status_services.event(&WorkspaceEvent::Stopped {
                        workspace_id,
                        deleted: false,
                        temporary_retained: false,
                    });
                    changed = true;
                }
                Some(_) => {
                    s.status_services.online(true);
                    changed = true;
                }
                None if opened_after.contains(workspace_id.as_str()) => {
                    s.status_services.online(true);
                    changed = true;
                }
                None => {}
            }
        }
    }
    let scope = catalogue_scope(s);
    if let Some(ui) = &mut s.workspace {
        for (index, entry) in ui.entries.iter_mut().enumerate() {
            if index == ui.active || !same_catalogue(entry, &scope) {
                continue;
            }
            if let Some(cache) = entry.cache.as_mut() {
                changed |= cache.reconcile_detached_online(opened_after, live);
            }
        }
    }
    changed
}

pub(crate) fn set_detached_online(s: &mut State, online: bool) -> bool {
    let mut changed = false;
    let active_detached = s.screen.is_launcher() && s.incoming.is_none();
    if active_detached {
        if s.git.owner.is_some() {
            crate::git::online(s, online);
            changed = true;
        }
        if let Some(files) = &mut s.files {
            files.online(online);
            changed = true;
        }
        if s.status_services.workspace_id().is_some() {
            s.status_services.online(online);
            changed = true;
        }
    }
    let scope = catalogue_scope(s);
    if let Some(ui) = &mut s.workspace {
        for (index, entry) in ui.entries.iter_mut().enumerate() {
            if index == ui.active || !same_catalogue(entry, &scope) {
                continue;
            }
            if let Some(cache) = entry.cache.as_mut() {
                changed |= cache.set_detached_online(online);
            }
        }
    }
    changed
}

pub(crate) fn mission_observation_project(s: &State) -> Option<&str> {
    // Cached streams belong to other occurrences. Only the current conversation
    // can carry this occurrence's events in place of the project observer.
    if !((crate::shell::right_panel_visible(s) && right_panel_tab(s) == RightPanelTab::Missions)
        || mission_has_reader(s))
        || s.incoming
            .as_ref()
            .is_some_and(|stream| !stream.is_closed())
    {
        return None;
    }
    let ui = s.workspace.as_ref()?;
    let entry = &ui.entries[ui.active];
    let backend = s.screen.launcher()?.connection.as_ref()?;
    if !entry
        .binding
        .as_ref()?
        .client
        .same_connection(&backend.client)
    {
        return None;
    }
    Some(entry.project.as_ref()?.id.as_str())
}

pub fn restore_files_mode(s: &mut State) {
    if let Some(mode) = s
        .workspace
        .as_ref()
        .and_then(view_state)
        .and_then(|view| view.files_mode)
        .and_then(crate::git::Mode::restore)
    {
        crate::git::set_mode(s, mode);
    }
}

pub fn capture_files_mode(s: &mut State) {
    if s.git.owner.is_none() {
        return;
    }
    let mode = crate::git::mode(s);
    let Some(ui) = &mut s.workspace else { return };
    if let Tab::Workspace(saved) = &mut ui.entries[ui.active].saved
        && (saved.view.files_mode.is_some() || mode != crate::git::Mode::Workspace)
        && saved.view.files_mode != Some(mode.key())
    {
        saved.view.files_mode = Some(mode.key());
        ui.changed();
    }
}
