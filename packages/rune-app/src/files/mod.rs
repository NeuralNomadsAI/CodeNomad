pub mod content_search;
mod copies;
pub(crate) use copies::open_copy;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) mod detached;
pub mod document;
mod errors;
pub(crate) mod html_preview;
mod links;
mod markdown_images;
mod path_search;
mod presentation;
pub mod reader;
pub mod request;
pub mod search;
pub mod state;
mod ui;
mod video;
pub(crate) mod view;
pub(crate) use path_search::{
    WorkspacePathTarget, open_workspace_path, path_search_query, workspace_path_matches,
    workspace_path_target,
};
pub use ui::Ui;
pub(crate) use view::{tree, tree_with_overlays};

pub(crate) fn has_preview(s: &crate::State) -> bool {
    s.files.as_ref().is_some_and(Ui::has_preview)
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn reader_detach_pending(s: &crate::State) -> bool {
    s.document_window.pending.is_some()
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub(super) fn reader_detach_pending(_s: &crate::State) -> bool {
    false
}

/// Returns whether the active file reader cannot be closed or replaced right now
/// (detach/redock in flight, pending save/check, reader IME composition, or an open confirmation).
pub(super) fn reader_transition_blocked(s: &crate::State) -> bool {
    reader_detach_pending(s)
        || s.files.as_ref().is_some_and(|files| {
            files.document.pending()
                || files.document.edit().is_composing()
                || files.document.confirmation().is_some()
        })
}

/// Closes a clean, idle, docked file preview to reveal the active conversation while leaving
/// detached reader windows, unsaved/pending edits, IME composition and open confirmations intact.
pub(crate) fn close_clean_docked_preview(s: &mut crate::State) {
    if reader_transition_blocked(s) {
        return;
    }
    if let Some(files) = &mut s.files
        && files.has_preview()
        && !files.document.has_unsaved_edits()
        && !files.document.dirty()
        && !files.document.writing()
    {
        files.close_reader();
    }
}

pub(crate) fn is_local(s: &crate::State) -> bool {
    s.files.as_ref().is_some_and(|ui| ui.local)
}

pub(crate) fn can_open_local_paths(s: &crate::State) -> bool {
    crate::platform::workspace_open::AVAILABLE
        && is_local(s)
        && s.screen
            .launcher()
            .is_none_or(|l| l.local_connection() && !l.authentication_required)
        && s.workspace.as_ref().is_none_or(|ui| {
            ui.active_workspace()
                .is_some_and(|(_, saved)| saved.backend_id.is_none())
        })
}

pub(crate) fn can_preview_backend(s: &crate::State, backend: &crate::backend::Backend) -> bool {
    s.files
        .as_ref()
        .is_some_and(|ui| ui.backend.workspace == backend.workspace && ui.uses_connection(backend))
}

pub(crate) fn can_list_backend(s: &crate::State, backend: &crate::backend::Backend) -> bool {
    s.files.as_ref().is_some_and(|ui| {
        ui.backend.workspace == backend.workspace
            && ui.uses_connection(backend)
            && ui.is_online()
            && !ui.stopped
    })
}

pub(crate) fn modal_open(s: &crate::State) -> bool {
    s.files.as_ref().is_some_and(|ui| {
        (!ui.detached && ui.document.confirmation().is_some()) || ui.actions.is_menu_open()
    })
}

pub(crate) fn poll_notices(s: &mut crate::State) -> bool {
    let saved = s
        .files
        .as_mut()
        .and_then(|ui| ui.observe_document_write().then(|| ui.backend.clone()));
    if let Some(backend) = &saved {
        crate::git::observe_file_write(s, backend);
        if let Some(source) = crate::settings::notification_source(s) {
            s.notifications.enqueue_outcome(
                source,
                crate::settings::notification_routing::Category::Files,
                None,
                crate::strings::t("instanceShell.rightPanel.toast.saveSuccess"),
                false,
            );
        }
    }
    saved.is_some() | view::poll_notices(s)
}

pub(crate) fn notify_open_failure(s: &mut crate::State, link: &str) {
    if let Some(source) = crate::settings::notification_source(s) {
        let message = rune_theme_codenomad::catalogue::format(
            crate::strings::locale(),
            "instanceShell.filesShell.toast.openError",
            &[("message", link)],
        );
        s.notifications.enqueue_outcome(
            source,
            crate::settings::notification_routing::Category::Files,
            None,
            message,
            true,
        );
    }
}

#[cfg(test)]
pub(crate) fn open_session_path(
    s: &mut crate::State,
    backend: &crate::backend::Backend,
    directory: String,
    path: String,
) -> bool {
    open_session_path_at(s, backend, directory, path, None)
}

pub(crate) fn open_session_path_at(
    s: &mut crate::State,
    backend: &crate::backend::Backend,
    directory: String,
    path: String,
    line_target: Option<rune_theme_codenomad::markdown::bare_paths::FileLineTarget>,
) -> bool {
    let Some(ui) = s
        .files
        .as_mut()
        .filter(|ui| ui.backend.workspace == backend.workspace && ui.uses_connection(backend))
    else {
        return false;
    };
    ui.open_session_path_at(directory, path, line_target)
}

pub(crate) fn poll_shell(
    s: &mut crate::State,
    now: f64,
    deferred: bool,
    tx: &mut rune::Tx,
) -> bool {
    // A page or the sign-in screen shown over the reader hides the controls that stop its video.
    if (crate::preview::has_active_preview(s) || s.launcher_replaces_project())
        && let Some(ui) = s.files.as_ref().filter(|ui| ui.has_preview())
    {
        ui.reader.pause_video();
    }
    if deferred {
        html_preview::sync(s, tx)
    } else {
        poll(s, now, tx)
    }
}

pub(crate) fn poll(s: &mut crate::State, now: f64, tx: &mut rune::Tx) -> bool {
    let notices = poll_notices(s) | copies::poll(s, tx);
    let changed = s.files.as_mut().is_some_and(|ui| {
        let selected = ui.sync_tree_focus(tx);
        let polled = ui.poll(now);
        if let Some(deadline) = ui.next_wake() {
            tx.wake_after(std::time::Duration::from_secs_f64(
                (deadline - now).max(0.0),
            ));
        }
        polled || selected
    });
    let actions = view::poll_actions(s, tx);
    let html = html_preview::sync(s, tx);
    notices | changed | actions | html
}

pub fn bind(s: &mut crate::State, backend: &crate::backend::Backend) {
    // The same conversation on a renewed sign-in or a new process, which gives the folder a new
    // ID and may listen elsewhere: what is open stays. Not after a sign-in screen.
    let reattached = !s.surface_moved();
    if let Some(ui) = s.files.as_mut() {
        if reattached && ui.backend.session == backend.session && !ui.uses_connection(backend) {
            if ui.backend.same_server(backend) {
                ui.reattach(backend);
                return;
            }
        } else if ui.backend.workspace == backend.workspace
            && ui.backend.base == backend.base
            && (ui.uses_connection(backend) || ui.backend.same_server(backend))
            && ui.backend.session.is_empty()
        {
            ui.rebind_session(backend);
            return;
        }
    }
    s.files = s.screen.launcher().and_then(|launcher| {
        let project = launcher
            .project
            .as_ref()
            .filter(|p| p.id == backend.workspace)?;
        Some(
            Ui::new(
                backend.clone(),
                project.path.clone(),
                s.reads.clone(),
                s.wake.clone(),
            )
            .with_local(
                !backend.client.relayed()
                    && crate::platform::workspace_open::is_local_desktop(
                        launcher.local_connection(),
                        &backend.base,
                    ),
            )
            .with_documents(
                s.documents.clone(),
                s.workspace
                    .as_ref()
                    .map_or_else(|| backend.workspace.clone(), |ui| ui.active_key().into()),
            )
            .with_draft_project(project.clone()),
        )
    });
}

pub(crate) fn detach_session(s: &mut crate::State) -> bool {
    let backend = s.screen.launcher().and_then(|launcher| {
        let mut backend = launcher.connection.clone()?;
        backend.workspace.clone_from(&launcher.project.as_ref()?.id);
        backend.session.clear();
        backend.session_directory = None;
        Some(backend)
    });
    let is_online = s.screen.launcher().is_some_and(|launcher| {
        launcher
            .project
            .as_ref()
            .is_some_and(|project| launcher.workspace_stream_online_for(&project.id))
    });
    if let Some(files) = &mut s.files {
        files.detach_session();
        files.online(is_online);
    } else if let Some(backend) = &backend {
        bind(s, backend);
        if let Some(files) = &mut s.files {
            files.online(is_online);
        }
    }
    let attach_git = s.git.owner.is_none() && backend.is_some();
    crate::git::detach_session_owner(s, backend.as_ref(), is_online);
    attach_git
}

pub(crate) fn project_opened(s: &mut crate::State) {
    let Some(mut backend) = s.screen.launcher().and_then(|launcher| {
        let mut backend = launcher.connection.clone()?;
        backend.workspace.clone_from(&launcher.project.as_ref()?.id);
        Some(backend)
    }) else {
        return;
    };
    let stream_online = s
        .screen
        .launcher()
        .is_some_and(|launcher| launcher.workspace_stream_online_for(&backend.workspace));
    backend.session.clear();
    backend.session_directory = None;
    bind(s, &backend);
    crate::git::connected(s, &backend);
    if let Some(files) = &mut s.files {
        files.online(stream_online);
    }
    crate::git::online(s, stream_online);
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod test_http;
#[cfg(test)]
mod tests;
