use super::super::{Entry, State, Tab};
use super::SessionRowStatus;
use crate::settings;

fn native_interrupted_boundary(s: &State, entry: &Entry, session_id: &str) -> Option<u64> {
    let l = s.screen.launcher()?;
    let conn = l.connection.as_ref()?;
    let project = entry.project.as_ref().or(l.project.as_ref())?;
    conn.session_interrupted_boundary(project, session_id)
}

fn session_has_blocking_activity(s: &State, session_id: &str) -> bool {
    if let Some(agent) = s.agent.as_ref()
        && (agent.has_session_permission(session_id) || agent.has_session_form(session_id))
    {
        return true;
    }
    s.workspace
        .as_ref()
        .and_then(|ui| ui.entries.get(ui.active))
        .and_then(|entry| entry.idle_markers.sessions.get(session_id))
        .is_some_and(|m| !m.pending_permissions.is_empty() || !m.pending_forms.is_empty())
}

pub(crate) fn session_parent_id(s: &State, session_id: &str) -> Option<String> {
    if let Some(l) = s.screen.launcher()
        && let (Some(conn), Some(project)) = (&l.connection, &l.project)
        && let Some(parent) = conn.session_parent_id(project, session_id)
    {
        return Some(parent);
    }
    let ui = s.workspace.as_ref()?;
    let entry = ui.entries.get(ui.active)?;
    entry.idle_markers.parent_id(session_id).map(str::to_owned)
}

impl State {
    pub(crate) fn active_is_child(&self, agent: Option<&crate::agent::Ui>) -> bool {
        let active = super::super::active_session(self);
        agent.is_some_and(|a| a.is_child && active.is_none_or(|id| id == a.session_id()))
            || active.is_some_and(|id| session_parent_id(self, id).is_some())
    }
}

pub(crate) fn session_children_ids(s: &State, parent_id: &str) -> Vec<String> {
    let Some(ui) = s.workspace.as_ref() else {
        return Vec::new();
    };
    let Some(entry) = ui.entries.get(ui.active) else {
        return Vec::new();
    };
    entry.idle_markers.children_of(parent_id)
}

pub(crate) fn session_parent_version(s: &State) -> u64 {
    s.workspace
        .as_ref()
        .and_then(|ui| ui.entries.get(ui.active))
        .map_or(0, |entry| entry.idle_markers.parent_version())
}

pub(crate) fn session_status_version(s: &State) -> u64 {
    s.workspace
        .as_ref()
        .and_then(|ui| ui.entries.get(ui.active))
        .map_or(0, |entry| entry.idle_markers.status_version())
}

pub(crate) fn active_has_clearable_badges(s: &State) -> bool {
    let tracker_has = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.get(ui.active))
        .is_some_and(|entry| entry.idle_markers.has_any_clearable());
    if tracker_has {
        return true;
    }
    let Some(l) = s.screen.launcher() else {
        return false;
    };
    let Some(conn) = l.connection.as_ref() else {
        return false;
    };
    let project = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.get(ui.active))
        .and_then(|entry| entry.project.as_ref())
        .or(l.project.as_ref());
    project.is_some_and(|p| conn.has_interrupted_sessions(p))
}

pub(crate) fn session_live_ids<'a>(s: &'a State) -> std::collections::HashSet<&'a str> {
    let mut out = std::collections::HashSet::new();
    if let Some(entry) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.get(ui.active))
    {
        entry.idle_markers.collect_live_ids(&mut out);
    }
    if let Some(agent) = s.agent.as_ref() {
        let own = agent.session_id();
        for p in &agent.permissions {
            let sid = p.target_session(own);
            if !sid.is_empty() {
                out.insert(sid);
            }
        }
        for (sid, ids) in &agent.external_permission_ids {
            if !sid.is_empty() && !ids.is_empty() {
                out.insert(sid.as_str());
            }
        }
        for f in &agent.forms {
            if !matches!(f.owner, crate::agent_api::FormOwner::Global(_)) {
                let sid = f.owner.session_id(own);
                if !sid.is_empty() {
                    out.insert(sid);
                }
            }
        }
        for (sid, ids) in &agent.external_form_ids {
            if !sid.is_empty() && !ids.is_empty() {
                out.insert(sid.as_str());
            }
        }
    }
    out
}

pub(crate) fn session_pending_input_ids<'a>(s: &'a State) -> std::collections::HashSet<&'a str> {
    let mut out = std::collections::HashSet::new();
    if let Some(entry) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.get(ui.active))
    {
        entry.idle_markers.collect_pending_input_ids(&mut out);
    }
    if let Some(agent) = s.agent.as_ref() {
        let own = agent.session_id();
        for p in &agent.permissions {
            let sid = p.target_session(own);
            if !sid.is_empty() {
                out.insert(sid);
            }
        }
        for (sid, ids) in &agent.external_permission_ids {
            if !sid.is_empty() && !ids.is_empty() {
                out.insert(sid.as_str());
            }
        }
        for f in &agent.forms {
            if !matches!(f.owner, crate::agent_api::FormOwner::Global(_)) {
                let sid = f.owner.session_id(own);
                if !sid.is_empty() {
                    out.insert(sid);
                }
            }
        }
        for (sid, ids) in &agent.external_form_ids {
            if !sid.is_empty() && !ids.is_empty() {
                out.insert(sid.as_str());
            }
        }
    }
    out
}

pub(crate) fn session_badge_state(s: &State, session_id: &str) -> Option<SessionRowStatus> {
    let active_tab = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.get(ui.active).map(|entry| (ui, entry)));
    let status = active_tab.and_then(|(ui, entry)| {
        entry.idle_markers.row_status(
            session_id,
            ui.clock,
            settings::keep_unseen_subagent_idle_status(s),
        )
    });
    if status == Some(SessionRowStatus::NeedsPermission)
        || s.agent
            .as_ref()
            .is_some_and(|a| a.has_session_permission(session_id))
    {
        return Some(SessionRowStatus::NeedsPermission);
    }
    if s.agent
        .as_ref()
        .is_some_and(|a| a.has_session_form(session_id))
    {
        return Some(SessionRowStatus::NeedsInput);
    }
    if let Some(status) = status {
        if status == SessionRowStatus::Interrupted && session_has_blocking_activity(s, session_id) {
            return None;
        }
        return Some(status);
    }
    let (_, entry) = active_tab?;
    if !session_has_blocking_activity(s, session_id)
        && let Some(boundary) = native_interrupted_boundary(s, entry, session_id)
        && entry
            .idle_markers
            .seen_interrupted
            .get(session_id)
            .is_none_or(|&seen| boundary > seen)
    {
        return Some(SessionRowStatus::Interrupted);
    }
    None
}

/// Workspace polling temporarily takes the UI out of State, including its reader owners.
pub(super) fn viewed_in<'a>(s: &State, entry: &'a Entry) -> Option<&'a str> {
    let Tab::Workspace(saved) = &entry.saved else {
        return None;
    };
    let session = saved.active_session_id.as_deref()?;
    let has_pending_interruption = s.agent.as_ref().is_some_and(|a| {
        a.has_own_permissions() || a.has_own_forms() || (!a.dock_collapsed && !a.ids().is_empty())
    });
    (s.notifications.main_window_focused()
        && !s.screen.is_launcher()
        && crate::launcher::pending_selection(s).is_none()
        && !has_pending_interruption
        && !crate::git::has_preview(s)
        && !crate::files::has_preview(s)
        && !entry
            .missions
            .as_ref()
            .is_some_and(crate::missions::Panel::has_reader)
        && !s
            .preview
            .shown
            .iter()
            .any(|(tab, id)| tab == &entry.key && id == session))
    .then_some(session)
}

/// The conversation the focused window shows, as the Idle marker's view check sees it.
pub(crate) fn viewed_session(s: &State) -> Option<&str> {
    let ui = s.workspace.as_ref()?;
    viewed_in(s, ui.entries.get(ui.active)?)
}

/// Publishes the app icon's conversation status, or unread notifications when the option is
/// off. Runs after Settings polling so a changed preference applies in the same turn.
pub(crate) fn publish_icon_status(s: &mut State) {
    let status = settings::icon_session_status(s).then(|| {
        s.workspace.as_ref().map_or_else(Default::default, |ui| {
            super::Tracker::icon_status_by_scope(ui.entries.iter().map(|entry| {
                (
                    super::authority::attested_server(entry),
                    entry.key_str(),
                    &entry.idle_markers,
                )
            }))
        })
    });
    s.notifications.set_session_status(status);
}

pub(crate) fn forget_deleted_session_markers(s: &mut State, ids: &[String]) {
    let Some(ui) = &mut s.workspace else {
        return;
    };
    let Some(entry) = ui.entries.get_mut(ui.active) else {
        return;
    };
    let mut seen_changed = false;
    for id in ids {
        entry.idle_markers.remove(id);
        if let Tab::Workspace(w) = &mut entry.saved
            && w.view.seen_interruptions.remove(id).is_some()
        {
            seen_changed = true;
        }
    }
    if seen_changed {
        ui.changed();
    }
}

pub(crate) fn clear_session_badge(s: &mut State, session_id: &str) -> bool {
    let boundary = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.get(ui.active))
        .and_then(|entry| native_interrupted_boundary(s, entry, session_id));
    let Some(ui) = &mut s.workspace else {
        return false;
    };
    let Some(entry) = ui.entries.get_mut(ui.active) else {
        return false;
    };
    let mut changed = entry.idle_markers.clear_badge(session_id);
    let mut persisted_changed = false;
    if let Some(boundary) = boundary
        && entry
            .idle_markers
            .seen_interrupted
            .get(session_id)
            .is_none_or(|&seen| boundary > seen)
    {
        entry
            .idle_markers
            .seen_interrupted
            .insert(session_id.to_owned(), boundary);
        entry.idle_markers.bump_status_version();
        if let Tab::Workspace(w) = &mut entry.saved {
            w.view
                .seen_interruptions
                .insert(session_id.to_owned(), boundary);
            crate::workspace::trim_seen_interruptions(&mut w.view.seen_interruptions);
            persisted_changed = true;
        }
        changed = true;
    }
    if persisted_changed {
        ui.changed();
    }
    changed
}

#[cfg(test)]
pub(crate) fn fixture_session_marker(
    s: &mut State,
    session_id: &str,
    parent_id: Option<&str>,
    status: SessionRowStatus,
) {
    let keep = settings::keep_unseen_subagent_idle_status(s);
    let Some(ui) = &mut s.workspace else {
        return;
    };
    let Some(entry) = ui.entries.get_mut(ui.active) else {
        return;
    };
    let now = ui.clock;
    match status {
        SessionRowStatus::NeedsPermission => {
            let id = format!("fixture-perm-{session_id}");
            entry.idle_markers.observe_permission_asked(
                session_id,
                id.clone(),
                Some(parent_id),
                now,
                keep,
            );
            entry.idle_markers.stamp_pending_hint(
                false,
                session_id,
                &id,
                codenomad_client::stream::pending_observation(),
            );
        }
        SessionRowStatus::NeedsInput => {
            let id = format!("fixture-form-{session_id}");
            entry.idle_markers.observe_form_created(
                session_id,
                id.clone(),
                Some(parent_id),
                now,
                keep,
            );
            entry.idle_markers.stamp_pending_hint(
                true,
                session_id,
                &id,
                codenomad_client::stream::pending_observation(),
            );
        }
        SessionRowStatus::Retrying {
            seconds,
            attempt,
            message,
        } => {
            entry.idle_markers.observe_retrying(
                session_id,
                now + seconds as f64,
                attempt,
                message,
                Some(parent_id),
                now,
                keep,
            );
        }
        SessionRowStatus::Working => {
            entry
                .idle_markers
                .observe_working(session_id, Some(parent_id), now, keep);
        }
        SessionRowStatus::Compacting => {
            entry
                .idle_markers
                .observe_compacting(session_id, Some(parent_id), now, keep);
        }
        SessionRowStatus::Interrupted => {
            entry
                .idle_markers
                .observe_interrupted(session_id, Some(parent_id), now, keep);
        }
        SessionRowStatus::Idle => {
            entry
                .idle_markers
                .observe_working(session_id, Some(parent_id), now, keep);
            entry
                .idle_markers
                .observe_idle(session_id, Some(parent_id), now);
        }
    }
}

#[cfg(test)]
pub(crate) fn fixture_confirm_session_absent(s: &mut State, session_id: &str) {
    let Some(ui) = &mut s.workspace else {
        return;
    };
    let Some(entry) = ui.entries.get_mut(ui.active) else {
        return;
    };
    let now = ui.clock;
    entry.idle_markers.apply_parent_outcome(
        session_id,
        super::ParentLookupOutcome::ConfirmedAbsent,
        now,
    );
}
