use super::super::{State, Tab, Ui, Workspace, primary_backend_scope, same_folder};
use super::closed_archive::normalize_closed_parallel_vecs;
use super::lookup::current_backend_scope;

impl Ui {
    pub(crate) fn inactive_recent_target(
        &self,
        key: &str,
    ) -> Option<(
        &str,
        &crate::backend::Backend,
        Option<&crate::launcher::saved_server::Selection>,
    )> {
        let entry = self.entries.iter().find(|entry| entry.key == key)?;
        let Tab::Workspace(w) = &entry.saved else {
            return None;
        };
        let backend = entry.binding.as_ref()?;
        let selected = entry.selected_server.as_ref();
        if w.temporary
            || backend.client.attestation_revoked()
            || backend.client.server_identity_mismatch()
            || backend.client.relayed() != selected.is_some()
            || selected.is_some_and(|server| {
                w.backend_id.as_ref() != Some(&server.profile.id) || w.server_id.is_none()
            })
            || w.server_id
                .as_deref()
                .is_some_and(|id| backend.client.server_identity() != Some(id))
        {
            return None;
        }
        Some((&w.folder, backend, selected))
    }
}

fn apply_folder_name(
    ui: &mut Ui,
    folder: &str,
    backend_id: &Option<String>,
    server_id: &Option<String>,
    raw_name: &str,
) -> bool {
    let next_name = Workspace::sanitize_project_name(raw_name);
    let mut changed = false;
    for entry in &mut ui.entries {
        if let Tab::Workspace(w) = &mut entry.saved
            && same_folder(&w.folder, folder)
            && &w.backend_id == backend_id
            && (backend_id.is_none() || &w.server_id == server_id)
            && w.project_name != next_name
        {
            w.project_name = next_name.clone();
            changed = true;
        }
    }
    for w in &mut ui.closed {
        if same_folder(&w.folder, folder)
            && &w.backend_id == backend_id
            && (backend_id.is_none() || &w.server_id == server_id)
            && w.project_name != next_name
        {
            w.project_name = next_name.clone();
            changed = true;
        }
    }
    if changed {
        ui.changed();
    }
    changed
}

pub fn rename_tab(s: &mut State, tab_key: &str, raw_name: &str) -> bool {
    let Some(ui) = &mut s.workspace else {
        return false;
    };
    let Some((folder, backend_id, server_id)) = ui
        .entries
        .iter()
        .find(|entry| entry.key == tab_key)
        .and_then(|entry| match &entry.saved {
            Tab::Workspace(w) => {
                Some((w.folder.clone(), w.backend_id.clone(), w.server_id.clone()))
            }
            Tab::Blank | Tab::SideCar(_) => None,
        })
    else {
        return false;
    };
    apply_folder_name(ui, &folder, &backend_id, &server_id, raw_name)
}

pub fn workspace_recent_folders(s: &State) -> Vec<(String, Option<String>, bool, Option<String>)> {
    let Some(ui) = s.workspace.as_ref() else {
        return Vec::new();
    };
    let (backend_id, server_id) = current_backend_scope(s);
    let matches_scope = |w: &Workspace| {
        w.backend_id == backend_id && (backend_id.is_none() || w.server_id == server_id)
    };
    let mut rows = Vec::new();
    for entry in &ui.entries {
        if let Tab::Workspace(w) = &entry.saved
            && matches_scope(w)
        {
            rows.push((
                w.folder.clone(),
                w.project_name.clone(),
                w.temporary || entry.project.as_ref().is_some_and(|p| p.temporary),
                Some(entry.key.clone()),
            ));
        }
    }
    for w in ui.closed.iter().rev() {
        if matches_scope(w) && !w.view.hidden_from_recents {
            rows.push((w.folder.clone(), w.project_name.clone(), w.temporary, None));
        }
    }
    rows
}

pub fn hidden_temporary_recent_folders(s: &State) -> Vec<String> {
    let Some(ui) = s.workspace.as_ref() else {
        return Vec::new();
    };
    let (backend_id, server_id) = current_backend_scope(s);
    ui.closed
        .iter()
        .filter(|w| {
            w.temporary
                && w.view.hidden_from_recents
                && w.backend_id == backend_id
                && (backend_id.is_none() || w.server_id == server_id)
        })
        .map(|w| w.folder.clone())
        .collect()
}

fn primary_host_backend_scope(s: &State) -> (Option<String>, Option<String>) {
    s.screen
        .launcher()
        .map_or((None, None), primary_backend_scope)
}

pub fn local_temporary_recent_folder(s: &State, folder: &str) -> bool {
    let (backend_id, server_id) = primary_host_backend_scope(s);
    let matches = |w: &Workspace| {
        w.backend_id == backend_id
            && (backend_id.is_none() || w.server_id == server_id)
            && same_folder(&w.folder, folder)
    };
    s.workspace.as_ref().is_some_and(|ui| {
        ui.entries.iter().any(|e| {
            matches!(&e.saved, Tab::Workspace(w) if matches(w)
                && (w.temporary || e.project.as_ref().is_some_and(|p| p.temporary)))
        }) || ui.closed.iter().any(|w| w.temporary && matches(w))
    }) || s.screen.launcher().is_some_and(|l| {
        crate::launcher::saved_server::host_projects(l)
            .iter()
            .any(|p| p.temporary && same_folder(&p.path, folder))
    })
}

pub fn rename_folder(s: &mut State, folder: &str, raw_name: &str) -> bool {
    let (backend_id, server_id) = current_backend_scope(s);
    let Some(ui) = &mut s.workspace else {
        return false;
    };
    apply_folder_name(ui, folder, &backend_id, &server_id, raw_name)
}

pub fn remove_closed_recent(s: &mut State, folder: &str) -> bool {
    let (backend_id, server_id) = current_backend_scope(s);
    let Some(ui) = &mut s.workspace else {
        return false;
    };
    normalize_closed_parallel_vecs(ui);
    let mut changed = false;
    for index in (0..ui.closed.len()).rev() {
        let w = &mut ui.closed[index];
        if !same_folder(&w.folder, folder)
            || w.backend_id != backend_id
            || (backend_id.is_some() && w.server_id != server_id)
        {
            continue;
        }
        if !w.view.has_pending_inputs() && !w.has_saved_draft() && w.attachment_parts.is_empty() {
            ui.closed.remove(index);
            ui.closed_restored.remove(index);
            ui.closed_derived_from.remove(index);
            ui.closed_unconfirmed_attempts.remove(index);
            changed = true;
        } else {
            changed |= !std::mem::replace(&mut w.view.hidden_from_recents, true);
        }
    }
    if changed {
        ui.changed();
    }
    changed
}
