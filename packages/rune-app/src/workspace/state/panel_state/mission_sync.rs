use super::super::{ProjectScope, State, Tab, Ui};
use super::{invalidate_owned_directories, mission_has_reader, right_panel_tab};
use crate::{missions, workspace::RightPanelTab};
use codenomad_client::transport::WorkspaceEvent;

pub(in crate::workspace::state) fn poll_missions(
    ui: &mut Ui,
    s: &State,
    tx: &mut rune::Tx,
) -> (bool, Vec<crate::backend::Backend>) {
    let finished = ui.mission_lifecycle.poll();
    let mut changed = ui.mission_lifecycle.take_deletion_settled() || !finished.is_empty();
    let mut auth_expired = Vec::new();
    let mut selection_changed = false;
    let mounted = crate::workspace::hooks::right_panel_visible(s);
    let replaced = crate::workspace::hooks::launcher_replaces_project(s);
    let current = &ui.entries[ui.active];
    let active_session = current
        .binding
        .as_ref()
        .map(|backend| backend.session.clone());
    let task_seen_scope = match &current.saved {
        Tab::Workspace(saved) => Some(ProjectScope::from_workspace(saved)),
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
        if crate::workspace::hooks::resolve_right_panel_tab(
            s,
            saved.view.right_panel,
            current
                .missions
                .as_ref()
                .is_some_and(missions::Panel::supported),
        ) == RightPanelTab::Missions))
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
    let mission_prefs = crate::settings::mission_preferences_snapshot(s);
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
            if let Some(prefs) = mission_prefs.as_ref() {
                panel.sync_live_prefs(brief_host.as_ref(), prefs);
            }
            changed |= panel.sync_task_seen(&mut shared_task_seen, &mut task_seen_changes);
            if replaced {
                panel.suspend();
                continue;
            }
            let visible = mounted
                && crate::workspace::hooks::resolve_right_panel_tab(
                    s,
                    saved.view.right_panel,
                    panel.supported(),
                ) == RightPanelTab::Missions;
            if visible || panel.has_reader() {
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
            }
            if visible && refresh_recovery {
                panel.refresh();
            }
            if !visible {
                panel.show(false);
            }
            if crate::workspace::hooks::panel_reads_deferred(s) && !panel.has_reader() {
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
            if panel.take_reader_focus_close() && panel.has_reader() {
                tx.focus("mission-reader-close", tx.focus_visible());
            }
            if !reader_auth_expired {
                let shown = mounted
                    && crate::workspace::hooks::resolve_right_panel_tab(
                        s,
                        saved.view.right_panel,
                        panel.supported(),
                    ) == RightPanelTab::Missions;
                panel.show(panel.supported() && shown);
                if panel.supported() && shown {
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
    if selection_changed {
        ui.changed();
    }
    (changed, auth_expired)
}

pub(in crate::workspace::state) fn drain_mission_goal_errors(s: &mut State) -> bool {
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
        crate::workspace::hooks::emit_notification_from(
            s,
            backend,
            crate::settings::notification_routing::Category::Sessions,
            message,
            true,
        );
        changed = true;
    }
    changed
}

impl Ui {
    pub(crate) fn suspend_missions(&mut self) {
        self.mission_lifecycle.confirmation = None;
        self.mission_lifecycle.retain_checks_for(None);
        if let Some(panel) = &mut self.entries[self.active].missions {
            panel.suspend();
        }
    }

    pub(crate) fn mission_event_hook(&self) -> fn(&mut State, Option<&WorkspaceEvent>) {
        mission_event
    }

    pub(crate) fn mission_observation_project(&self, s: &State) -> Option<&str> {
        // Cached streams belong to other occurrences. Only the current conversation
        // can carry this occurrence's events in place of the project observer.
        if !((crate::workspace::hooks::right_panel_visible(s)
            && right_panel_tab(s) == RightPanelTab::Missions)
            || mission_has_reader(s))
            || s.incoming
                .as_ref()
                .is_some_and(|stream| !stream.is_closed())
        {
            return None;
        }
        let entry = &self.entries[self.active];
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
            invalidate_owned_directories(s, workspace_id);
            crate::workspace::hooks::on_worktrees_changed(s, workspace_id);
        }
        None => {
            if let Some(workspace_id) = s
                .workspace
                .as_ref()
                .and_then(|ui| ui.entries[ui.active].project.as_ref())
                .map(|project| project.id.clone())
            {
                invalidate_owned_directories(s, &workspace_id);
                crate::workspace::hooks::on_worktrees_changed(s, &workspace_id);
            }
        }
        _ => {}
    }
    // No observer may grant demand; the real mounted occurrence owns it.
    if !(crate::workspace::hooks::right_panel_visible(s)
        && right_panel_tab(s) == RightPanelTab::Missions)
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

#[cfg(test)]
pub(crate) fn mission_observation_project(s: &State) -> Option<&str> {
    s.workspace
        .as_ref()
        .and_then(|ui| ui.mission_observation_project(s))
}
