use super::super::State;
use super::right_panel_tab;
use crate::{missions, workspace::RightPanelTab};
use rune::{El, edit::TextEdit};
use rune_theme_codenomad::layout::Layout;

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
        let actions = (!action_items.is_empty()).then(|| {
            action_items
                .into_iter()
                .fold(rune::col().full_width(), |col, child| col.child(child))
        });
        missions::panel_body_with_model_prefs(
            panel,
            mission_edit,
            actions,
            Some(std::rc::Rc::new(open_mission_question)),
            touch,
            on_mission_reader_open,
            missions::ModelAccess {
                preferences: s.settings.shared.clone(),
                open_providers: open_mission_providers,
            },
        )
    })
}

pub(crate) fn mission_has_reader(s: &State) -> bool {
    s.workspace
        .as_ref()
        .is_some_and(|ui| ui.mission_has_reader(s))
}

impl super::super::Ui {
    pub(crate) fn mission_has_reader(&self, s: &State) -> bool {
        !crate::workspace::hooks::launcher_replaces_project(s)
            && self.entries[self.active]
                .missions
                .as_ref()
                .is_some_and(missions::Panel::has_reader)
    }

    pub(crate) fn close_mission_reader(&mut self) -> Option<String> {
        self.entries[self.active].missions.as_mut()?.close_reader()
    }
}

pub(crate) fn close_mission_reader(s: &mut State) -> Option<String> {
    s.workspace.as_mut()?.close_mission_reader()
}

pub(crate) fn restore_mission_reader_focus(s: &State, back: Option<String>, tx: &mut rune::Tx) {
    let visible = crate::workspace::hooks::right_panel_visible(s)
        && right_panel_tab(s) == RightPanelTab::Missions;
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

pub(crate) fn mission_reader(s: &State, viewport: [f32; 2]) -> El {
    if !mission_has_reader(s) {
        return rune::el();
    }
    let Some(panel) = mission_owner(s) else {
        return rune::el();
    };
    missions::reader_view_with_open(
        panel,
        mission_reader_owner,
        mission_workflow_graph,
        viewport,
        Some(std::rc::Rc::new(open_mission_conversation)),
        Some(std::rc::Rc::new(open_mission_question)),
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

fn mission_workflow_graph<'a>(
    s: &'a mut State,
    scope: &std::rc::Rc<()>,
) -> &'a mut rune_theme_codenomad::missions::workflow::WorkflowGraphState {
    let matches = !crate::workspace::hooks::launcher_replaces_project(s)
        && s.workspace
            .as_ref()
            .and_then(|ui| ui.entries[ui.active].missions.as_ref())
            .is_some_and(|panel| std::rc::Rc::ptr_eq(&panel.scope, scope));
    if matches
        && let Some(ui) = s.workspace.as_mut()
        && let Some(panel) = ui.entries[ui.active].missions.as_mut()
    {
        return panel.reader.workflow_graph_mut();
    }
    s.rejected_workflow_graph
        .get_or_insert_with(Box::default)
        .as_mut()
}

fn open_mission_providers(s: &mut State, _: &mut rune::Tx) {
    crate::settings::open_providers(s);
}

fn mission_reader_owner(s: &mut State) -> (Option<&mut missions::Panel>, &mut TextEdit) {
    let panel = (!crate::workspace::hooks::launcher_replaces_project(s))
        .then_some(s.workspace.as_mut())
        .flatten()
        .and_then(|ui| ui.entries[ui.active].missions.as_mut());
    (panel, &mut s.rejected_edit)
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
    crate::workspace::hooks::right_panel_visible(s)
        && crate::workspace::hooks::right_panel_shown_tab(s) == RightPanelTab::Missions
        && s.workspace.as_ref().is_some_and(|ui| {
            ui.entries[ui.active]
                .missions
                .as_ref()
                .is_some_and(|panel| panel.deleting())
        })
}

pub(crate) fn mission_confirmation(s: &State) -> Option<El> {
    if !crate::workspace::hooks::right_panel_visible(s)
        || crate::workspace::hooks::right_panel_shown_tab(s) != RightPanelTab::Missions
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
    if !crate::workspace::hooks::right_panel_visible(s)
        || right_panel_tab(s) != RightPanelTab::Missions
    {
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
    if !crate::workspace::hooks::right_panel_visible(s)
        || right_panel_tab(s) != RightPanelTab::Missions
    {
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
    if !crate::workspace::hooks::right_panel_visible(s)
        || right_panel_tab(s) != RightPanelTab::Missions
    {
        return;
    }
    let Some(ui) = &mut s.workspace else {
        return;
    };
    let entry = &mut ui.entries[ui.active];
    if let Some(panel) = &mut entry.missions {
        panel.control(&entry.key, &mut ui.mission_lifecycle, source, gesture);
    }
}

fn recover(s: &mut State, source: &missions::Source, revision: u64) {
    if !crate::workspace::hooks::right_panel_visible(s)
        || right_panel_tab(s) != RightPanelTab::Missions
    {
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
            revision,
        );
    }
}

fn open_mission_conversation(s: &mut State, session_id: String, tx: &mut rune::Tx) {
    open_mission_target(s, session_id, None, tx);
}

pub(in crate::workspace::state) fn follow_mission_conversation(s: &mut State, tx: &mut rune::Tx) {
    if !mission_owner(s).is_some_and(missions::Panel::has_pending_conversation) {
        return;
    }
    let Some(launcher) = s.screen.launcher() else {
        return;
    };
    let only_session = if launcher.pending {
        if s.screen.is_launcher() || s.phase == crate::Phase::Failed {
            return;
        }
        let Some(id) = crate::workspace::active_session(s) else {
            return;
        };
        Some(id.to_owned())
    } else {
        None
    };
    let ticket = s.notifications.navigation_ticket();
    if let Some((id, question)) = active_missions(s)
        .and_then(|panel| panel.take_pending_conversation_at(only_session.as_deref(), Some(ticket)))
    {
        open_mission_target(s, id, question, tx);
    }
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
    let panel_open = crate::workspace::hooks::right_panel_visible(s)
        && right_panel_tab(s) == RightPanelTab::Missions;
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
        && (crate::workspace::can_rebind_session(s, &session_id)
            || crate::workspace::can_change_session(s));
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
        close_mission_reader(s);
        crate::chat::reading::restore_position(s, tx);
        s.shell.close_floating(tx);
    }
    crate::workspace::hooks::launcher_choose_mission_conversation(
        s,
        session_id,
        Some(panel_epoch),
        question,
        tx,
    );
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
    let panel_open = crate::workspace::hooks::right_panel_visible(s)
        && right_panel_tab(s) == RightPanelTab::Missions;
    (panel_open || panel.has_reader())
        && panel.navigation_epoch() == epoch
        && question.map_or_else(
            || panel.matches_active_conversation_target(session_id),
            |question| panel.matches_active_question(question),
        )
}

pub(crate) fn retry_stale_mission_follow(s: &mut State, epoch: (u64, u64), ticket: u64) {
    if crate::workspace::hooks::right_panel_visible(s)
        && right_panel_tab(s) == RightPanelTab::Missions
        && let Some(panel) = active_missions(s)
    {
        panel.retry_followed_conversation(epoch, ticket);
    }
}

fn mission_owner(s: &State) -> Option<&missions::Panel> {
    let ui = s.workspace.as_ref()?;
    ui.entries[ui.active].missions.as_ref()
}

fn mission_edit(s: &mut State) -> (Option<&mut missions::Panel>, &mut TextEdit) {
    let visible = crate::workspace::hooks::right_panel_visible(s)
        && right_panel_tab(s) == RightPanelTab::Missions;
    let panel = s.workspace.as_mut().and_then(|ui| {
        visible
            .then(|| &mut ui.entries[ui.active])
            .and_then(|entry| entry.missions.as_mut())
    });
    (panel, &mut s.rejected_edit)
}
