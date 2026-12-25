//! What a deletion or a replaced server needs from projects that are not the shown one.
use super::{ProjectScope, State, Tab, drafts};
use crate::{backend::Backend, catalog::Project};
use codenomad_client::http::ServerSource;

/// The workspaces one server's tabs were opened on: a saved server's, or the local one's.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn server_project_ids(s: &State, backend_id: Option<&str>) -> Vec<String> {
    s.workspace.as_ref().map_or_else(Vec::new, |ui| {
        ui.entries
            .iter()
            .filter(|entry| matches!(&entry.saved, Tab::Workspace(w) if w.backend_id.as_deref() == backend_id))
            .filter_map(|entry| entry.project.as_ref().map(|project| project.id.clone()))
            .collect()
    })
}

/// `None` once no tab holds the project, else its tab's connection and project when bound.
pub(crate) fn project_binding(
    s: &State,
    scope: &ProjectScope,
) -> Option<Option<(Backend, Project)>> {
    let Some(ui) = &s.workspace else {
        return Some(None);
    };
    let mut tabs = ui
        .entries
        .iter()
        .filter(|entry| matches!(&entry.saved, Tab::Workspace(w) if scope.matches(w)))
        .peekable();
    tabs.peek()?;
    Some(tabs.find_map(|entry| entry.binding.clone().zip(entry.project.clone())))
}

/// A deletion confirmed for a project that is not shown: its drafts are recovered and its marks
/// dropped, without reading or moving anything of the shown one.
pub(crate) fn forget_deleted_in(
    s: &mut State,
    scope: &ProjectScope,
    ids: &[String],
    source: &ServerSource,
) {
    for id in ids {
        let Some(ui) = &mut s.workspace else {
            return;
        };
        let mut marks_changed = false;
        for entry in &mut ui.entries {
            let Tab::Workspace(saved) = &mut entry.saved else {
                continue;
            };
            if !scope.matches(saved) {
                continue;
            }
            entry.idle_markers.remove(id);
            marks_changed |= saved.view.seen_interruptions.remove(id).is_some();
            // Still that tab's chat: its draft is recovered once the chat is left.
            if saved.active_session_id.as_deref() == Some(id.as_str()) {
                entry.pending_deleted.insert(id.clone());
            }
        }
        if marks_changed {
            ui.changed();
        }
        // One at a time: the queue is bounded and a conversation can hold many.
        let _ = ui
            .deleted_sessions
            .0
            .try_send((scope.clone(), id.clone(), source.clone()));
        drafts::drain_window_deleted_sessions(s);
    }
}

/// The saved drafts of the project's first tab.
#[cfg(test)]
pub(crate) fn fixture_drafts(s: &State, folder: &str) -> Vec<(String, String)> {
    s.workspace
        .iter()
        .flat_map(|ui| &ui.entries)
        .find_map(|entry| match &entry.saved {
            Tab::Workspace(saved) if saved.folder == folder => {
                Some(saved.drafts.clone().into_iter().collect())
            }
            _ => None,
        })
        .unwrap_or_default()
}
