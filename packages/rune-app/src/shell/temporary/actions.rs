use super::{
    InFlightAbandon, PendingCreate, PendingDiscard, PendingKeep, PendingReconcile, QueuedAbandon,
    dialog, host_supports_temporary,
};
use crate::{
    State, backend::Backend, launcher, platform, shell::blocked_by_higher_modal, workspace,
};
use codenomad_client::bounded;
use rune::Tx;

pub(crate) fn trigger_reconnect_reconcile(s: &mut State) {
    if !workspace::has_temporary_tabs(s) || !host_supports_temporary(s) {
        return;
    }
    let Some((backend, connection_generation)) = s.screen.launcher().and_then(|l| {
        (l.saved_server.is_none() && !l.authentication_required)
            .then(|| Some((l.connection.clone()?, l.connection_generation())))
            .flatten()
    }) else {
        return;
    };
    let epoch = s.temporary.reconcile_epoch;
    let (out, rx) = bounded(1);
    let wake = s.wake.clone();
    let req_backend = backend.clone();
    platform::spawn(async move {
        let result = req_backend.temporary_folders().await;
        if out.try_send(result).is_ok() {
            wake();
        }
    });
    s.temporary.reconcile_folders = Some(Box::new(PendingReconcile {
        connection_generation,
        epoch,
        backend,
        rx,
    }));
}

pub(crate) fn can_create(s: &State) -> bool {
    if s.temporary.in_flight() || !workspace::input_ready(s) || !host_supports_temporary(s) {
        return false;
    }
    let Some(l) = s.screen.launcher() else {
        return false;
    };
    if l.saved_server.is_none()
        && (l.connection.is_none() || l.authentication_required || l.pending)
    {
        return false;
    }
    match &s.workspace {
        Some(ui) => {
            workspace::active_workspace(s).is_none() || ui.tab_count() < workspace::MAX_TABS_LIMIT
        }
        None => true,
    }
}

pub(crate) fn create(s: &mut State, tx: &mut Tx) -> bool {
    if !can_create(s) || !launcher::saved_server::use_home(s, tx) {
        return false;
    }
    let Some((backend, connection_generation)) = s
        .screen
        .launcher()
        .and_then(|l| Some((l.connection.clone()?, l.connection_generation())))
    else {
        return false;
    };
    s.temporary.generation = s.temporary.generation.wrapping_add(1);
    let generation = s.temporary.generation;
    let (out, rx) = bounded(1);
    let wake = s.wake.clone();
    let req_backend = backend.clone();
    platform::spawn(async move {
        let result = req_backend.create_temporary_folder().await;
        match out.try_send(result) {
            Ok(()) => wake(),
            Err(err) => {
                if let Ok(created) = err.into_inner() {
                    let _ = req_backend
                        .abandon_temporary_folder(&created.path, None)
                        .await;
                }
            }
        }
    });
    s.temporary.creating = Some(Box::new(PendingCreate {
        generation,
        connection_generation,
        backend,
        rx,
    }));
    true
}

pub(crate) fn can_keep_active(s: &State) -> bool {
    !s.temporary.in_flight()
        && !blocked_by_higher_modal(s)
        && workspace::active_temporary_workspace(s).is_some()
}

pub(crate) fn keep_active(s: &mut State, tx: &mut Tx) -> bool {
    if !can_keep_active(s) {
        return false;
    }
    let Some(info) = workspace::active_temporary_workspace(s) else {
        return false;
    };
    start_keep(s, info, false, tx)
}

pub(crate) fn can_keep_tab(s: &State, id: &str) -> bool {
    !s.temporary.in_flight()
        && !blocked_by_higher_modal(s)
        && workspace::temporary_tab_info(s, id).is_some()
}

pub(crate) fn keep_tab(s: &mut State, id: &str, tx: &mut Tx) -> bool {
    if s.temporary.in_flight() || blocked_by_higher_modal(s) {
        return false;
    }
    let Some(info) = workspace::temporary_tab_info(s, id) else {
        return false;
    };
    start_keep(s, info, false, tx)
}

pub(crate) fn queue_close_after_restore(s: &mut State, tab_key: &str) {
    s.temporary.pending_close_tab = Some(tab_key.to_owned());
}

pub(crate) fn request_close(s: &mut State, tab_key: &str, tx: &mut Tx) -> bool {
    if s.temporary.in_flight() || blocked_by_higher_modal(s) {
        return false;
    }
    let Some(info) = workspace::temporary_tab_info(s, tab_key) else {
        workspace::close_ordinary(s, tab_key, tx);
        return s
            .workspace
            .as_ref()
            .is_none_or(|ui| ui.active_key() != tab_key);
    };
    if info.untouched {
        start_discard(s, tab_key, true, None, tx);
        s.temporary.discarding.is_some()
    } else {
        dialog::open_dialog(s, tab_key, None, tx)
    }
}

fn is_palette_internal_focus(key: &str) -> bool {
    key.starts_with("command-palette-")
        && key != rune_theme_codenomad::shell::command_palette::TRIGGER
}

pub(super) fn capture_return_focus(s: &mut State, tab_key: &str, tx: &Tx) -> Option<String> {
    s.temporary
        .pending_return_focus
        .take()
        .filter(|key| !is_palette_internal_focus(key))
        .or_else(|| {
            tx.focused()
                .filter(|key| !is_palette_internal_focus(key))
                .map(str::to_owned)
        })
        .or_else(|| Some(format!("t-{tab_key}")))
}

pub(super) fn same_abandon_target(current: &Backend, orig: &Backend) -> bool {
    current.base == orig.base
        && matches!(
            (
                current.client.server_identity(),
                orig.client.server_identity(),
            ),
            (Some(a), Some(b)) if a == b
        )
}

pub(super) fn spawn_abandon(
    s: &mut State,
    backend: Backend,
    path: String,
    request_id: Option<String>,
) {
    let (out, rx) = bounded(1);
    let wake = s.wake.clone();
    let req_backend = backend.clone();
    let req_path = path.clone();
    let req_id = request_id.clone();
    platform::spawn(async move {
        let result = req_backend
            .abandon_temporary_folder(&req_path, req_id.as_deref())
            .await;
        if out.try_send(result).is_ok() {
            wake();
        }
    });
    s.temporary.in_flight_abandons.push(InFlightAbandon {
        backend,
        path,
        request_id,
        rx,
    });
}

pub(crate) fn queue_abandon(
    s: &mut State,
    backend: Backend,
    path: String,
    request_id: Option<String>,
) {
    if let Some(l) = s.screen.launcher() {
        if l.authentication_required || s.temporary.in_flight_abandons.len() >= 16 {
            if s.temporary.pending_abandons.len() < 16 {
                s.temporary.pending_abandons.push(QueuedAbandon {
                    backend,
                    path,
                    request_id,
                });
            }
            return;
        }
        if let Some(conn) = l
            .connection
            .as_ref()
            .filter(|c| same_abandon_target(c, &backend))
        {
            let cleanup = conn.clone();
            spawn_abandon(s, cleanup, path, request_id);
            return;
        }
    }
    if s.temporary.in_flight_abandons.len() < 16 {
        spawn_abandon(s, backend, path, request_id);
    } else if s.temporary.pending_abandons.len() < 16 {
        s.temporary.pending_abandons.push(QueuedAbandon {
            backend,
            path,
            request_id,
        });
    }
}

pub(super) fn start_keep(
    s: &mut State,
    info: workspace::TemporaryTabInfo,
    close_after: bool,
    tx: &mut Tx,
) -> bool {
    s.temporary.generation = s.temporary.generation.wrapping_add(1);
    let generation = s.temporary.generation;
    let (out, rx) = bounded(1);
    let wake = s.wake.clone();
    let backend = info.backend.clone();
    let req_backend = info.backend;
    let workspace_id = info.project.id;
    platform::spawn(async move {
        let result = req_backend.keep_temporary_workspace(&workspace_id).await;
        if out.try_send(result).is_ok() {
            wake();
        }
    });
    s.temporary.keeping = Some(Box::new(PendingKeep {
        generation,
        backend,
        tab_key: info.tab_key,
        folder: info.folder,
        project_name: info.project_name,
        backend_id: info.backend_id,
        server_id: info.server_id,
        close_after,
        rx,
    }));
    tx.instant();
    true
}

pub(super) fn start_discard(
    s: &mut State,
    tab_key: &str,
    quiet: bool,
    captured_focus: Option<String>,
    tx: &mut Tx,
) {
    let return_focus = captured_focus.or_else(|| capture_return_focus(s, tab_key, tx));
    let Some(stashed) = workspace::stash_for_discard(s, tab_key, return_focus, tx) else {
        return;
    };
    crate::shell::blank_cleanup::abort_for_project(s, &stashed.project.id);
    s.temporary.generation = s.temporary.generation.wrapping_add(1);
    let generation = s.temporary.generation;
    let (out, rx) = bounded(1);
    let wake = s.wake.clone();
    let backend = stashed.backend.clone();
    let workspace_id = stashed.project.id.clone();
    platform::spawn(async move {
        let result = backend
            .discard_temporary_workspace(&workspace_id, quiet)
            .await;
        if out.try_send(result).is_ok() {
            wake();
        }
    });
    s.temporary.discarding = Some(Box::new(PendingDiscard {
        generation,
        stashed: Box::new(stashed),
        quiet,
        rx,
    }));
    tx.instant();
}
