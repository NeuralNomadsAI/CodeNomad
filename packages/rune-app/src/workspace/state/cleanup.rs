use super::{State, Tab, Ui, strip};
use crate::{Phase, backend::Backend, preview};

/// Shared local protection check across workspace tabs and closed tabs used by both
/// manual and automatic blank-session cleanup sweeps.
pub(super) fn session_protected_in_workspace(s: &State, ui: &Ui, session_id: &str) -> bool {
    if !codenomad_client::history::valid_id(session_id)
        || session_id.starts_with("ses_cn_schedule_")
        || s.command_receipts.has_for_session(session_id)
    {
        return true;
    }
    if let Some(l) = s.screen.launcher()
        && (l.rebind_after_send.as_deref() == Some(session_id)
            || (!s.screen.is_launcher() && l.visits.current() == Some(session_id)))
    {
        return true;
    }
    for entry in &ui.entries {
        if entry_protects_session(ui, entry, session_id) {
            return true;
        }
    }
    if let Some(stashed) = s.temporary.stashed_for_snapshot()
        && entry_protects_session(ui, &stashed.entry, session_id)
    {
        return true;
    }
    ui.closed
        .iter()
        .any(|saved| saved_protects_session(saved, session_id))
}

fn saved_protects_session(saved: &super::Workspace, session_id: &str) -> bool {
    saved
        .view
        .pending_commands
        .values()
        .any(|command| command.session == session_id)
        || saved
            .drafts
            .get(session_id)
            .is_some_and(|text| !text.is_empty())
        || saved.attachment_drafts.contains(session_id)
        || saved.attachment_parts.contains_key(session_id)
}

/// Local safety check for manual blank-session cleanup.
/// Returns `true` when `session_id` is absent, reserved, currently open/active,
/// has unsent drafts/attachments/unconfirmed prompts, or is mid-rebind.
pub(crate) fn session_cleanup_protected(s: &State, project_id: &str, session_id: &str) -> bool {
    if !codenomad_client::history::valid_id(session_id)
        || session_id.starts_with("ses_cn_schedule_")
        || s.command_receipts.has_for_session(session_id)
    {
        return true;
    }
    if let Some(l) = s.screen.launcher()
        && l.project.as_ref().is_some_and(|p| p.id == project_id)
        && l.rebind_after_send.as_deref() == Some(session_id)
    {
        return true;
    }
    let Some(ui) = &s.workspace else {
        let Some(l) = s.screen.launcher() else {
            return true;
        };
        if l.project.as_ref().is_none_or(|p| p.id != project_id) {
            return true;
        }
        let known = l.sessions.iter().any(|row| row.id == session_id)
            || l.linked.rows.iter().any(|row| row.id == session_id);
        if !known {
            return true;
        }
        if !s.screen.is_launcher()
            && (l.visits.current() == Some(session_id)
                || s.phase != Phase::Ready
                || s.composer.device.busy()
                || !s.draft.text.is_empty()
                || !s.composer.draft.attachments.is_empty()
                || s.composer.attachments_missing
                || s.composer.unconfirmed_id().is_some()
                || s.command_receipts.has_for_state(s))
        {
            return true;
        }
        return false;
    };

    let mut known_in_project = false;
    for (index, entry) in ui.entries.iter().enumerate() {
        let is_active = index == ui.active;
        let matches_project = if is_active {
            s.screen
                .launcher()
                .and_then(|l| l.project.as_ref())
                .is_some_and(|p| p.id == project_id)
        } else {
            entry.project.as_ref().is_some_and(|p| p.id == project_id)
        };
        if matches_project {
            let has_row = if is_active {
                s.screen.launcher().is_some_and(|l| {
                    l.sessions.iter().any(|row| row.id == session_id)
                        || l.linked.rows.iter().any(|row| row.id == session_id)
                })
            } else {
                entry.sessions.iter().any(|row| row.id == session_id)
                    || entry.linked.rows.iter().any(|row| row.id == session_id)
            };
            known_in_project |= has_row;
        }
    }
    if !known_in_project {
        return true;
    }
    session_protected_in_workspace(s, ui, session_id)
}

pub(crate) fn remove_cleaned_session(s: &mut State, source: &Backend, session_id: &str) {
    let mut ui = s.workspace.take();
    remove_cleaned_session_in(s, ui.as_mut(), source, session_id);
    s.workspace = ui;
}

/// Both sweeps verify the launcher connection before accepting the delete receipt.
pub(super) fn remove_cleaned_session_in(
    s: &mut State,
    ui: Option<&mut Ui>,
    source: &Backend,
    session_id: &str,
) {
    if source.client.server_identity_mismatch()
        || !s
            .screen
            .launcher()
            .and_then(|l| l.connection.as_ref())
            .is_some_and(|current| {
                current.base == source.base && current.client.same_connection(&source.client)
            })
    {
        return;
    }
    let server = source.client.server_identity();
    if let Some(ui) = ui {
        for (index, entry) in ui.entries.iter_mut().enumerate() {
            // A confirmed write still belongs to its connection after the last stream closes.
            let matches = match &entry.binding {
                Some(target) => {
                    target.base == source.base
                        && !target.client.server_identity_mismatch()
                        && (target.client.same_connection(&source.client)
                            || server.is_some_and(|id| target.client.server_identity() == Some(id)))
                }
                None => strip::matches_launcher_host(entry, s),
            };
            if !matches {
                continue;
            }
            preview::on_catalogue_session_deleted(
                s,
                session_id,
                &entry.key,
                entry.binding.as_ref().unwrap_or(source),
            );
            entry.idle_markers.remove(session_id);
            if index != ui.active {
                entry.sessions.retain(|row| row.id != session_id);
                entry.linked.rows.retain(|row| row.id != session_id);
                entry.listed_sessions.remove(session_id);
                entry.visits.forget(&[session_id.to_owned()]);
            }
        }
    } else {
        preview::on_session_deleted(s, session_id);
    }
    if let Some(l) = s.screen.launcher_mut() {
        let before = l.sessions.len() + l.linked.rows.len();
        l.sessions.retain(|row| row.id != session_id);
        l.linked.rows.retain(|row| row.id != session_id);
        l.listed_sessions.remove(session_id);
        l.search_results.forget_session(session_id);
        l.visits.forget(&[session_id.to_owned()]);
        if l.sessions.len() + l.linked.rows.len() != before {
            l.bump_sessions_revision();
        }
    }
}

fn entry_protects_session(ui: &super::Ui, entry: &super::Entry, session_id: &str) -> bool {
    if entry.idle_markers.is_working(session_id) {
        return true;
    }
    if entry.rebind_after_send.as_deref() == Some(session_id) {
        return true;
    }
    if let Tab::Workspace(saved) = &entry.saved {
        if saved.active_session_id.as_deref() == Some(session_id) {
            return true;
        }
        if ui.has_closed_unconfirmed_for(saved, session_id)
            || saved.view.pending_prompts.contains_key(session_id)
            || saved_protects_session(saved, session_id)
        {
            return true;
        }
    }
    entry
        .live_drafts
        .get(session_id)
        .is_some_and(super::drafts::LiveDraft::has_content)
        || entry.pending_drafts.contains(session_id)
}
