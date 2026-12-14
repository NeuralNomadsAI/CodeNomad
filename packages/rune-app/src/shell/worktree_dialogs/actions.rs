use super::{
    Creation, CreationReply, PASSIVE_INVENTORY_RETRY_CAP, active_scope, close_create, close_delete,
    handle_unauthorized, refresh_after_mutation, revoke_missing_delete_target, scope_key,
    start_inventory_read,
};
use crate::{
    State, launcher, platform,
    shell::notifications::{self, Category},
    strings::{t, with_locale},
};
use codenomad_client::{
    TryRecvError, bounded,
    runtime::Instant as RuntimeInstant,
    session_actions::is_unauthorized,
    worktrees::{
        WorktreeActionError, WorktreeDeleteErrorKind, sanitize_error_message,
        valid_new_worktree_slug,
    },
};
use rune::Tx;
use rune_theme_codenomad::catalogue;

pub(super) fn submit_create(s: &mut State, tx: &mut Tx) {
    let valid = s.shell.worktree_dialogs.create.as_ref().is_some_and(|d| {
        s.current_scope(&d.scope) && !d.submitting && valid_new_worktree_slug(&d.input.text)
    });
    if !valid {
        return;
    }
    let can_place_now = crate::git::can_place(s);
    let Some(dialog) = s.shell.worktree_dialogs.create.as_mut() else {
        return;
    };
    let slug = dialog.input.text.trim().to_owned();
    let from_slug = dialog.from_slug.clone();
    let backend = dialog.backend.clone();
    let project = dialog.project.clone();
    let should_place = !backend.session.is_empty() && can_place_now;
    dialog.submitting = true;
    dialog.error = None;
    let (done_tx, done_rx) = bounded(1);
    let flight = CreationReply {
        rx: done_rx,
        origin: launcher::placement::server(&backend),
        family: Default::default(),
    };
    let origin = flight.origin.clone();
    let family = flight.family.clone();
    let wake = s.wake.clone();
    platform::spawn(async move {
        let result = async {
            let created = backend.create_worktree(&slug, &from_slug).await?;
            let placement = if should_place {
                Some(
                    launcher::placement::move_family(
                        origin,
                        &backend,
                        &project,
                        &backend.session,
                        &from_slug,
                        &created.slug,
                        |members| *family.lock().unwrap() = members.clone(),
                    )
                    .await,
                )
            } else {
                None
            };
            let name = created
                .branch
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(slug);
            Ok(Creation { name, placement })
        }
        .await;
        let _ = done_tx.send(result).await;
        wake();
    });
    dialog.flight = Some(flight);
    tx.instant();
}

pub(super) fn confirm_delete(s: &mut State, target: &str, tx: &mut Tx) {
    let valid = s.shell.worktree_dialogs.delete.as_ref().is_some_and(|d| {
        s.current_scope(&d.scope)
            && !d.submitting
            && !d.target_gone
            && d.selected_slug == target
            && s.shell
                .worktree_dialogs
                .removable_trees()
                .iter()
                .any(|tree| tree.slug == target)
    });
    if !valid {
        return;
    }
    let Some(dialog) = s.shell.worktree_dialogs.delete.as_mut() else {
        return;
    };
    let slug = dialog.selected_slug.clone();
    let force = dialog.can_force && dialog.force;
    let backend = dialog.backend.clone();
    dialog.submitting = true;
    dialog.error = None;
    let (done_tx, done_rx) = bounded(1);
    let wake = s.wake.clone();
    platform::spawn(async move {
        let result = backend.delete_worktree(&slug, force).await.map(|()| slug);
        let _ = done_tx.send(result).await;
        wake();
    });
    dialog.flight = Some(done_rx);
    tx.instant();
}

pub(super) fn copy_delete_error(s: &mut State, sanitized: bool, tx: &mut Tx) {
    let Some(raw) = s
        .shell
        .worktree_dialogs
        .delete
        .as_ref()
        .and_then(|d| d.error.as_ref())
        .map(|err| {
            if err.message.trim().is_empty() {
                t("instanceShell.worktree.delete.error.fallback").to_owned()
            } else {
                err.message.clone()
            }
        })
    else {
        return;
    };
    let payload = if sanitized {
        sanitize_error_message(&raw)
    } else {
        raw
    };
    if payload.trim().is_empty() {
        notifications::emit(
            s,
            Category::Copy,
            None,
            t("instanceShell.worktree.delete.error.copyFailure"),
        );
        return;
    }
    tx.copy(payload);
    let key = if sanitized {
        "instanceShell.worktree.delete.error.copySanitizedSuccess"
    } else {
        "instanceShell.worktree.delete.error.copySuccess"
    };
    notifications::emit(s, Category::Copy, None, t(key));
}

pub(super) fn cause_and_next_step_keys(
    kind: WorktreeDeleteErrorKind,
    can_force: bool,
) -> (&'static str, &'static str) {
    match kind {
        WorktreeDeleteErrorKind::LocalChanges => (
            "instanceShell.worktree.delete.error.cause.localChanges",
            if can_force {
                "instanceShell.worktree.delete.error.nextStep.localChanges"
            } else {
                "instanceShell.worktree.delete.error.nextStep.unknown"
            },
        ),
        WorktreeDeleteErrorKind::InUse => (
            "instanceShell.worktree.delete.error.cause.inUse",
            "instanceShell.worktree.delete.error.nextStep.inUse",
        ),
        WorktreeDeleteErrorKind::NotFound => (
            "instanceShell.worktree.delete.error.cause.notFound",
            "instanceShell.worktree.delete.error.nextStep.notFound",
        ),
        WorktreeDeleteErrorKind::PermissionDenied => (
            "instanceShell.worktree.delete.error.cause.permissionDenied",
            "instanceShell.worktree.delete.error.nextStep.permissionDenied",
        ),
        WorktreeDeleteErrorKind::Unknown => (
            "instanceShell.worktree.delete.error.cause.unknown",
            "instanceShell.worktree.delete.error.nextStep.unknown",
        ),
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    let active = active_scope(s);
    let next_key = active
        .as_ref()
        .map(|(backend, project, gen_id)| scope_key(backend, project, *gen_id));
    if s.shell.worktree_dialogs.scope_key != next_key {
        s.shell.worktree_dialogs.reset_scope(next_key);
        changed = true;
    }

    let dialog_open =
        s.shell.worktree_dialogs.create.is_some() || s.shell.worktree_dialogs.delete.is_some();
    if !dialog_open
        && s.shell.worktree_dialogs.inventory_retry_failures >= PASSIVE_INVENTORY_RETRY_CAP
    {
        s.shell.worktree_dialogs.inventory_retry_at = None;
    }

    let should_retry_inventory = s
        .shell
        .worktree_dialogs
        .inventory_retry_at
        .is_some_and(|at| RuntimeInstant::now() >= at);
    if should_retry_inventory {
        s.shell.worktree_dialogs.inventory_retry_at = None;
        s.shell.worktree_dialogs.inventory_attempted = false;
    }

    if let Some((backend, _, _)) = &active
        && s.git.owner.is_some()
        && !s.shell.worktree_dialogs.inventory_attempted
        && s.shell.worktree_dialogs.inventory_read.is_none()
    {
        start_inventory_read(s, backend.clone(), false);
    }

    if let Some((backend, rx)) = s.shell.worktree_dialogs.inventory_read.take() {
        match rx.try_recv() {
            Ok(Ok(worktrees)) => {
                let updated = s.shell.worktree_dialogs.inventory.as_ref() != Some(&worktrees);
                let git_differs = crate::git::worktrees_inventory(s) != Some(&worktrees);
                s.shell.worktree_dialogs.inventory_retry_at = None;
                s.shell.worktree_dialogs.inventory_retry_failures = 0;
                s.shell.worktree_dialogs.inventory = Some(worktrees);
                if git_differs {
                    crate::git::fence_older_worktree_read(s, &backend);
                }
                changed |= updated | revoke_missing_delete_target(s, tx);
            }
            Ok(Err(unauthorized)) => {
                if unauthorized {
                    handle_unauthorized(s, &backend);
                } else {
                    s.shell.worktree_dialogs.schedule_inventory_retry();
                }
            }
            Err(TryRecvError::Empty) => {
                s.shell.worktree_dialogs.inventory_read = Some((backend, rx));
            }
            Err(TryRecvError::Closed) => {
                s.shell.worktree_dialogs.schedule_inventory_retry();
            }
        }
    }

    if let Some(dialog) = s.shell.worktree_dialogs.create.as_ref()
        && (!s.current_scope(&dialog.scope)
            || active.as_ref().is_none_or(|(backend, _, _)| {
                !backend.client.same_connection(&dialog.backend.client)
            }))
    {
        s.shell.worktree_dialogs.dismiss_create();
        changed = true;
    }
    s.shell.worktree_dialogs.detached_creations.retain(|reply| {
        match reply.rx.try_recv() {
            Err(TryRecvError::Empty) => return true,
            Ok(Ok(Creation {
                placement: Some(Ok(launcher::placement::Placement::Held(origin, hold))),
                ..
            })) => {
                s.git.hold_placement_for(origin, hold);
            }
            _ => {}
        }
        changed = true;
        false
    });
    if let Some(dialog) = s.shell.worktree_dialogs.delete.as_ref()
        && !s.current_scope(&dialog.scope)
    {
        s.shell.worktree_dialogs.delete = None;
        changed = true;
    }

    if let Some(flight_result) = s.shell.worktree_dialogs.create.as_mut().and_then(|dialog| {
        let flight = dialog.flight.as_ref()?;
        match flight.rx.try_recv() {
            Ok(res) => {
                dialog.flight = None;
                Some(res)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Closed) => {
                dialog.flight = None;
                Some(Err(WorktreeActionError {
                    status: None,
                    code: None,
                    message: String::new(),
                    unauthorized: false,
                }))
            }
        }
    }) {
        changed = true;
        match flight_result {
            Ok(Creation { name, placement }) => {
                let dialog = s.shell.worktree_dialogs.create.take().unwrap();
                let placed = match placement {
                    None => true,
                    Some(Ok(outcome)) => outcome.apply_created(s, tx),
                    Some(Err(error)) if is_unauthorized(error.as_ref()) => {
                        handle_unauthorized(s, &dialog.backend);
                        return true;
                    }
                    Some(Err(_)) => false,
                };
                refresh_after_mutation(s, &dialog.project.id);
                if let Some(target) = dialog.return_focus {
                    tx.return_focus(target, tx.focus_visible());
                }
                let loc = crate::settings::app_locale(s);
                with_locale(loc, || {
                    let message = catalogue::format(
                        loc,
                        "instanceShell.worktree.create.success",
                        &[("slug", &name)],
                    );
                    if placed {
                        notifications::emit(s, Category::Settings, None, message);
                    } else {
                        notifications::emit_outcome(
                            s,
                            Category::Settings,
                            Some(message),
                            t("sessionList.worktreeMove.error"),
                            true,
                        );
                    }
                });
            }
            Err(err) => {
                if err.unauthorized {
                    if let Some(dialog) = s.shell.worktree_dialogs.create.take() {
                        handle_unauthorized(s, &dialog.backend);
                    }
                } else {
                    let loc = crate::settings::app_locale(s);
                    let display = with_locale(loc, || {
                        if err.is_nested_folder_unavailable() {
                            t("instanceShell.worktree.create.nestedFolderUnavailable").to_owned()
                        } else if err.message.trim().is_empty() {
                            t("instanceShell.worktree.create.error").to_owned()
                        } else {
                            err.message.clone()
                        }
                    });
                    if let Some(dialog) = s.shell.worktree_dialogs.create.as_mut() {
                        dialog.submitting = false;
                        dialog.error = Some(display);
                    }
                }
            }
        }
    }

    if let Some(flight_result) = s.shell.worktree_dialogs.delete.as_mut().and_then(|dialog| {
        let rx = dialog.flight.as_ref()?;
        match rx.try_recv() {
            Ok(res) => {
                dialog.flight = None;
                Some(res)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Closed) => {
                dialog.flight = None;
                Some(Err(WorktreeActionError {
                    status: None,
                    code: None,
                    message: String::new(),
                    unauthorized: false,
                }))
            }
        }
    }) {
        changed = true;
        match flight_result {
            Ok(slug) => {
                let display_name = s.shell.worktree_dialogs.label_for_slug(&slug);
                let done = s.shell.worktree_dialogs.delete.take();
                if let Some(dialog) = done {
                    refresh_after_mutation(s, &dialog.workspace_id);
                    if let Some(target) = dialog.return_focus {
                        tx.return_focus(target, tx.focus_visible());
                    }
                }
                let loc = crate::settings::app_locale(s);
                with_locale(loc, || {
                    let message = catalogue::format(
                        loc,
                        "instanceShell.worktree.delete.success",
                        &[("slug", &display_name)],
                    );
                    notifications::emit(s, Category::Settings, None, message);
                });
            }
            Err(err) => {
                let workspace_id = s
                    .shell
                    .worktree_dialogs
                    .delete
                    .as_ref()
                    .map(|d| d.workspace_id.clone());
                if err.unauthorized {
                    if let Some(dialog) = s.shell.worktree_dialogs.delete.take() {
                        handle_unauthorized(s, &dialog.backend);
                    }
                } else {
                    if let Some(dialog) = s.shell.worktree_dialogs.delete.as_mut() {
                        dialog.submitting = false;
                        dialog.error = Some(err);
                    }
                    if let Some(workspace_id) = workspace_id {
                        refresh_after_mutation(s, &workspace_id);
                    }
                }
            }
        }
    }

    if changed {
        tx.instant();
    }
    changed
}
