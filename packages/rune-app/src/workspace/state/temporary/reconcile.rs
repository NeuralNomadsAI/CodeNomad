use super::super::{
    Cache, State, Tab, Tx, backend_scope, busy, capture, close_blocked, same_folder, tabs,
};
use super::{finish_discarded, restore_stashed, stashed_has_in_memory_state};

fn current_backend_identity(s: &State) -> Option<(Option<String>, Option<String>)> {
    s.screen.launcher().map(backend_scope)
}

fn matches_backend(
    w: &crate::workspace::Workspace,
    backend_id: Option<&str>,
    server_id: Option<&str>,
) -> bool {
    w.backend_id.as_deref() == backend_id
        && (backend_id.is_none() || w.server_id.as_deref() == server_id)
}

pub(crate) fn clear_temporary_mark(
    s: &mut State,
    folder: &str,
    backend_id: Option<&str>,
    server_id: Option<&str>,
) -> bool {
    let mut changed = false;
    if let Some(ui) = &mut s.workspace {
        for item in &mut ui.entries {
            if let Tab::Workspace(w) = &mut item.saved
                && same_folder(&w.folder, folder)
                && matches_backend(w, backend_id, server_id)
            {
                if w.temporary {
                    w.temporary = false;
                    changed = true;
                }
                item.unmarked_by_registry = false;
                if let Some(project) = &mut item.project
                    && project.temporary
                {
                    project.temporary = false;
                    changed = true;
                }
            }
        }
        for w in &mut ui.closed {
            if same_folder(&w.folder, folder)
                && matches_backend(w, backend_id, server_id)
                && w.temporary
            {
                w.temporary = false;
                changed = true;
            }
        }
        if changed {
            ui.changed();
        }
    }
    if let Some(stashed) = s.temporary.stashed_for_snapshot_mut()
        && let Tab::Workspace(w) = &mut stashed.entry.saved
        && same_folder(&w.folder, folder)
        && matches_backend(w, backend_id, server_id)
    {
        if w.temporary
            || stashed.entry.unmarked_by_registry
            || stashed.project.temporary
            || stashed.entry.project.as_ref().is_some_and(|p| p.temporary)
        {
            stashed.clear_temporary();
            changed = true;
            if let Some(ui) = &mut s.workspace {
                ui.changed();
            }
        }
    }
    if let Some((current_backend, current_server)) = current_backend_identity(s)
        && current_backend.as_deref() == backend_id
        && (backend_id.is_none() || current_server.as_deref() == server_id)
        && let Some(l) = s.screen.launcher_mut()
    {
        for project in l.project.iter_mut().chain(&mut l.projects) {
            if same_folder(&project.path, folder) && project.temporary {
                project.temporary = false;
                changed = true;
            }
        }
    }
    changed
}

pub(crate) fn reconcile_temporary_folders(s: &mut State, folders: &[String]) -> bool {
    let Some((backend_id, server_id)) = current_backend_identity(s) else {
        return false;
    };
    let mut changed = false;
    let mut cleared_tabs = Vec::new();
    if let Some(ui) = &mut s.workspace {
        for item in &mut ui.entries {
            if let Tab::Workspace(w) = &mut item.saved
                && matches_backend(w, backend_id.as_deref(), server_id.as_deref())
            {
                let is_temp = folders.iter().any(|f| same_folder(f, &w.folder));
                if w.temporary != is_temp {
                    w.temporary = is_temp;
                    if !is_temp {
                        item.unmarked_by_registry = true;
                        cleared_tabs.push(item.key.clone());
                    } else {
                        item.unmarked_by_registry = false;
                    }
                    changed = true;
                }
                if let Some(project) = &mut item.project
                    && project.temporary != is_temp
                {
                    project.temporary = is_temp;
                    changed = true;
                }
            }
        }
        for w in &mut ui.closed {
            if matches_backend(w, backend_id.as_deref(), server_id.as_deref()) {
                let is_temp = folders.iter().any(|f| same_folder(f, &w.folder));
                if w.temporary != is_temp {
                    w.temporary = is_temp;
                    changed = true;
                }
            }
        }
        if changed {
            ui.changed();
        }
    }
    if let Some(stashed) = s.temporary.stashed_for_snapshot_mut()
        && let Tab::Workspace(w) = &mut stashed.entry.saved
        && matches_backend(w, backend_id.as_deref(), server_id.as_deref())
    {
        let is_temp = folders.iter().any(|f| same_folder(f, &w.folder));
        let mut stashed_changed = false;
        if w.temporary != is_temp {
            w.temporary = is_temp;
            stashed.entry.unmarked_by_registry = !is_temp;
            stashed_changed = true;
        }
        if let Some(project) = &mut stashed.entry.project
            && project.temporary != is_temp
        {
            project.temporary = is_temp;
            stashed_changed = true;
        }
        if stashed.project.temporary != is_temp {
            stashed.project.temporary = is_temp;
            stashed_changed = true;
        }
        if stashed_changed {
            changed = true;
            if let Some(ui) = &mut s.workspace {
                ui.changed();
            }
        }
    }
    if let Some(l) = s.screen.launcher_mut() {
        for project in l.project.iter_mut().chain(&mut l.projects) {
            let is_temp = folders.iter().any(|f| same_folder(f, &project.path));
            if project.temporary != is_temp {
                project.temporary = is_temp;
                changed = true;
            }
        }
    }
    for tab_key in cleared_tabs {
        crate::workspace::hooks::temporary_dismiss_for_tab(s, &tab_key);
    }
    changed
}

fn has_unsaved_temporary_state(s: &State, index: usize) -> bool {
    let Some(ui) = &s.workspace else {
        return false;
    };
    let Some(item) = ui.entries.get(index) else {
        return false;
    };
    let active = ui.active == index;
    let active_device_state = active
        && (s.composer.device.busy() || crate::composer::recall::fresh(s).1.inline_usage().0 != 0);
    let form_drafts = if active {
        s.agent
            .as_ref()
            .is_some_and(crate::agent::Ui::has_unsaved_form_drafts)
    } else {
        item.cache
            .as_ref()
            .is_some_and(Cache::has_unsaved_form_drafts)
    };
    active_device_state
        || form_drafts
        || close_blocked(s, index)
        || item.has_in_memory_only_drafts()
}

pub(crate) fn close_after_keep(s: &mut State, tab_key: &str, tx: &mut Tx) -> bool {
    capture(s);
    if busy(s) {
        return false;
    }
    let blocked = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.iter().position(|item| item.key == tab_key))
        .is_none_or(|index| has_unsaved_temporary_state(s, index));
    if blocked {
        return false;
    }
    tabs::close_ordinary(s, tab_key, tx);
    true
}

pub(crate) fn detach_dead_temporary(s: &mut State, tab_key: &str, tx: &mut Tx) -> bool {
    capture(s);
    let blocked = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.iter().position(|item| item.key == tab_key))
        .is_none_or(|index| has_unsaved_temporary_state(s, index));
    if blocked {
        return false;
    }
    if let Some(project_id) = s.workspace.as_ref().and_then(|ui| {
        let index = ui.entries.iter().position(|item| item.key == tab_key)?;
        if ui.active == index {
            s.screen
                .launcher()
                .and_then(|l| l.project.as_ref())
                .map(|p| p.id.clone())
        } else {
            ui.entries[index].project.as_ref().map(|p| p.id.clone())
        }
    }) {
        crate::workspace::hooks::abort_blank_cleanup_for_project(s, &project_id);
    }
    crate::workspace::hooks::temporary_dismiss_for_tab(s, tab_key);
    tabs::detach_local_without_release(s, tab_key, true, tx);
    true
}

pub(crate) fn detach_stopped_temporary(
    s: &mut State,
    workspace_id: &str,
    deleted: bool,
    temporary_retained: bool,
    tx: &mut Tx,
) -> bool {
    capture(s);
    let keep_drafts = !(deleted && !temporary_retained);
    let stopped = s.temporary.take_stopped(workspace_id);
    let had_stashed = stopped.is_some();
    if let Some(mut stashed) = stopped {
        crate::workspace::hooks::temporary_bump_reconcile_epoch(s);
        if keep_drafts && stashed_has_in_memory_state(s, &stashed) {
            stashed.clear_dead_binding();
            restore_stashed(s, *stashed, false, tx);
        } else {
            finish_discarded(s, *stashed, keep_drafts, false, tx);
        }
    }
    let keys: Vec<String> = s
        .workspace
        .as_ref()
        .map(|ui| {
            ui.entries
                .iter()
                .enumerate()
                .filter(|(index, item)| {
                    let matches_workspace =
                        item.project.as_ref().is_some_and(|p| p.id == workspace_id);
                    let matches_temp = matches!(
                        &item.saved,
                        Tab::Workspace(w)
                            if w.temporary || (!keep_drafts && item.unmarked_by_registry)
                    );
                    if !matches_workspace || !matches_temp {
                        return false;
                    }
                    // When the server retained the folder on disk, never forcefully drop a tab
                    // carrying in-memory-only drafts/attachments, unsaved file edits, or pending forms.
                    if keep_drafts && has_unsaved_temporary_state(s, *index) {
                        return false;
                    }
                    true
                })
                .map(|(_, item)| item.key.clone())
                .collect()
        })
        .unwrap_or_default();
    if keys.is_empty() {
        return had_stashed;
    }
    crate::workspace::hooks::abort_blank_cleanup_for_project(s, workspace_id);
    for tab_key in keys {
        crate::workspace::hooks::temporary_dismiss_for_tab(s, &tab_key);
        tabs::detach_local_without_release(s, &tab_key, keep_drafts, tx);
    }
    true
}
