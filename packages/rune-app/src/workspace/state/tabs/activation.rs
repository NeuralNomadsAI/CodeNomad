use super::super::super::hooks;
use super::super::{Cache, State, Tab, TextEdit, Tx, active_session, capture, capture_files_mode};

pub(in crate::workspace::state) fn stash(s: &mut State) {
    // History browsing is temporary; inactive tabs retain only their fresh draft.
    crate::composer::cancel_auto_session(s);
    crate::composer::recall::restore(s);
    s.composer.on_tab_stash();
    capture_files_mode(s);
    capture(s);
    s.attachments.cancel();
    s.composer.picker.reset();
    s.composer.device.cancel();
    crate::chat::suspend(s);
    if let Some(files) = &mut s.files {
        files.activate(false);
    }
    if let Some(git) = &mut s.git.owner {
        git.activate(false);
    }
    hooks::suspend_shell_panels_for_stash(s);
    s.loading_from_connected_workspace = false;
    let cache = Cache::take(s);
    if let Some(ui) = &mut s.workspace {
        let stamp = ui
            .entries
            .iter()
            .map(|entry| entry.history_touched)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let entry = &mut ui.entries[ui.active];
        entry.history_touched = stamp;
        entry.catalogue.pause(ui.clock);
        entry.cache = Some(cache);
        entry.wanted_panels = s.shell.wanted;
        if let Some(l) = s.screen.launcher_mut() {
            entry.selected_server = l.capture_saved_server();
            entry.project = l.project.clone();
            let had_rows = !l.sessions.is_empty() || !l.linked.rows.is_empty();
            entry.sessions = std::mem::take(&mut l.sessions);
            entry.listed_sessions = std::mem::take(&mut l.listed_sessions);
            entry.creation_uncertain = l.creation_uncertain;
            entry.creation_uncertain_linked = l.creation_uncertain_linked.take();
            entry.rebind_after_send = l.rebind_after_send.take();
            l.adopt_recovered_for = None;
            entry.next = l.next.take();
            entry.linked = std::mem::take(&mut l.linked);
            if had_rows {
                l.bump_sessions_revision();
            }
            entry.consumed_cursors = std::mem::take(&mut l.consumed_cursors);
            entry.visits = std::mem::take(&mut l.visits);
            entry.sidebar_edits = Some((
                std::mem::replace(&mut l.title, TextEdit::new("")),
                l.show_title,
                std::mem::replace(&mut l.search, TextEdit::new("")),
                l.show_search,
            ));
        }
    }
}

pub(in crate::workspace::state) fn activate(s: &mut State, tx: &mut Tx) {
    let active_is_sidecar = s
        .workspace
        .as_ref()
        .is_some_and(|ui| matches!(ui.entries[ui.active].saved, Tab::SideCar(_)));
    let sidecar_changed = s.workspace.as_ref().is_some_and(|ui| {
        let entry = &ui.entries[ui.active];
        let next = matches!(entry.saved, Tab::SideCar(_)).then_some(&entry.key);
        ui.sidecar_activation.as_ref().map(|(key, _)| key) != next
    });
    if (sidecar_changed || !active_is_sidecar) && crate::preview::has_sidecar_preview(s) {
        crate::preview::close_sidecar_preview(s, tx);
    }
    s.shell.leave_project();
    let Some(ui) = &mut s.workspace else {
        return;
    };
    ui.selection_clock += 1;
    let item = &mut ui.entries[ui.active];
    item.last_selected = ui.selection_clock;
    if let Some(in_flight) = item.background_restore.take() {
        ui.openings.revoke_intent(in_flight.intent());
    }
    if sidecar_changed {
        ui.sidecar_activation = match &item.saved {
            Tab::SideCar(_) => Some((item.key.clone(), false)),
            _ => None,
        };
    }
    s.shell.wanted = item.wanted_panels;
    let mut server_switched = false;
    if let Some(l) = s.screen.launcher_mut() {
        server_switched = l.activate_saved_server(item.selected_server.clone());
        let restored_project = (!item.background_only)
            .then(|| item.project.clone())
            .flatten();
        l.set_project(restored_project);
        l.sessions = std::mem::take(&mut item.sessions);
        l.listed_sessions = std::mem::take(&mut item.listed_sessions);
        l.next = item.next.take();
        l.linked = std::mem::take(&mut item.linked);
        l.bump_sessions_revision();
        l.consumed_cursors = std::mem::take(&mut item.consumed_cursors);
        l.visits = std::mem::take(&mut item.visits);
        l.folder = TextEdit::new(match &item.saved {
            Tab::Workspace(w) => w.folder.as_str(),
            _ => "",
        });
        l.creation_uncertain = std::mem::take(&mut item.creation_uncertain);
        l.creation_uncertain_linked = std::mem::take(&mut item.creation_uncertain_linked);
        l.rebind_after_send = item.rebind_after_send.take();
        l.error = l.creation_uncertain.then_some("rune.create_error");
        (l.title, l.show_title, l.search, l.show_search) = item
            .sidebar_edits
            .take()
            .unwrap_or_else(|| (TextEdit::new(""), false, TextEdit::new(""), false));
    }
    if server_switched {
        s.session_snapshots.clear();
    }
    let cached_lock = match &ui.entries[ui.active].saved {
        Tab::Workspace(saved) => saved.active_session_id.as_deref().and_then(|session_id| {
            ui.closed_unconfirmed_id(saved, session_id)
                .map(str::to_owned)
        }),
        Tab::Blank | Tab::SideCar(_) => None,
    };
    #[cfg(not(target_arch = "wasm32"))]
    let startup_mutating = ui.persistence.mutating;
    let item = &mut ui.entries[ui.active];
    if let Some(cache) = item.cache.take() {
        #[cfg(not(target_arch = "wasm32"))]
        let mut cache = cache;
        #[cfg(not(target_arch = "wasm32"))]
        if startup_mutating {
            cache.forget_transcript_cache();
        }
        cache.apply(s);
        s.panel_scripts.revalidate();
        if let Some(attempt_id) = cached_lock
            && s.composer.unconfirmed_state().is_none()
        {
            s.composer
                .restore_unconfirmed(crate::composer::UnconfirmedPrompt::locked(attempt_id));
        }
        if s.screen.is_launcher() {
            s.tool_diff_preferences.reset_history_size();
        }
        s.renew_scope();
        if s.screen
            .launcher()
            .is_some_and(|l| l.authentication_required)
        {
            s.show_launcher();
        } else if s
            .screen
            .launcher()
            .is_some_and(|l| l.rebind_after_send.is_some())
            && crate::workspace::session_loaded(s)
        {
            s.show_chat();
        }
        if active_session(s).is_none()
            && s.screen
                .launcher()
                .and_then(|l| l.connection.as_ref())
                .is_some_and(|backend| {
                    s.files
                        .as_ref()
                        .is_some_and(|files| !files.uses_connection(backend))
                })
        {
            crate::files::project_opened(s);
        }
        if let Some(files) = &mut s.files {
            files.activate(true);
        }
        if let Some(git) = &mut s.git.owner {
            git.activate(true);
        }
    } else {
        let restore = match &item.saved {
            Tab::Workspace(w) => Some(w.clone()),
            _ => None,
        };
        let reuse_project = item
            .background_only
            .then(|| {
                let project = item.project.clone()?;
                let binding = item.binding.as_ref()?;
                // A folder a replaced server dropped is opened again from its path.
                if s.screen
                    .launcher()
                    .is_some_and(|l| l.lost_project(&project.id))
                {
                    return None;
                }
                let same_conn = s
                    .screen
                    .launcher()
                    .and_then(|l| l.connection.as_ref())
                    .is_some_and(|conn| binding.client.same_connection(&conn.client));
                same_conn.then_some(project)
            })
            .flatten();
        s.show_launcher();
        if let Some(saved) = restore {
            if let Some(project) = reuse_project {
                hooks::launcher_restore_opened(s, project, saved);
            } else {
                hooks::launcher_restore(s, saved);
            }
        }
    }
    crate::settings::tab_activated(s);
    crate::chat::resume(s, tx);
    tx.instant();
}
