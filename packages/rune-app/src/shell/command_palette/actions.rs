//! Scoped async session actions triggered from the Command Palette and global hotkeys:
//! compact, undo, redo, and session-wide tool/reasoning pruning.
use crate::{
    State,
    backend::Backend,
    launcher, platform,
    shell::{
        notifications::{self, Category},
        shortcuts,
    },
    strings::{locale, t, with_locale},
    workspace,
};
use codenomad_client::{
    Receiver, TryRecvError, bounded,
    message_actions::{
        CleanupOutcome, CleanupPlan, CleanupSelection, PruneBlocked, PruneUnavailable,
    },
    session_actions::is_unauthorized,
};
use rune::Tx;
use rune_theme_codenomad::{catalogue, shell::command_palette as theme};
use std::rc::Rc;

pub(super) struct PruneConfirm {
    pub scope: Rc<()>,
    backend: Backend,
    plan: Option<CleanupPlan>,
    selection: CleanupSelection,
    counts: Option<(usize, usize, usize)>,
    older_count: usize,
    pub submitting: bool,
    pub return_focus: Option<String>,
}

enum PruneScanError {
    Unauthorized,
    Unavailable,
    Blocked(String),
    Failed(String),
}

enum Flight {
    Compact {
        scope: Rc<()>,
        backend: Backend,
        session_id: String,
        rx: Receiver<Result<(), (String, bool)>>,
    },
    Undo {
        scope: Rc<()>,
        backend: Backend,
        session_id: String,
        rx: Receiver<Result<Option<(String, String)>, bool>>,
    },
    Redo {
        scope: Rc<()>,
        backend: Backend,
        session_id: String,
        rx: Receiver<Result<Option<String>, bool>>,
    },
    PruneScan {
        scope: Rc<()>,
        backend: Backend,
        return_focus: Option<String>,
        rx: Receiver<Result<CleanupPlan, PruneScanError>>,
    },
    PruneApply {
        scope: Rc<()>,
        backend: Backend,
        title: String,
        return_focus: Option<String>,
        rx: Receiver<CleanupOutcome>,
    },
}

impl Flight {
    fn scope(&self) -> &Rc<()> {
        match self {
            Flight::Compact { scope, .. }
            | Flight::Undo { scope, .. }
            | Flight::Redo { scope, .. }
            | Flight::PruneScan { scope, .. }
            | Flight::PruneApply { scope, .. } => scope,
        }
    }
}

#[derive(Default)]
pub(super) struct Host {
    flight: Option<Flight>,
    // A scope change can replace the foreground action, never a submitted write.
    cleanups: Vec<Flight>,
    pub prune_confirm: Option<Box<PruneConfirm>>,
}

impl Host {
    #[cfg(test)]
    pub(super) fn busy(&self) -> bool {
        self.flight.is_some() || !self.cleanups.is_empty()
    }

    pub(super) fn busy_for(&self, s: &State) -> bool {
        self.flight.iter().chain(&self.cleanups).any(|flight| {
            s.current_scope(flight.scope())
                || matches!(flight, Flight::PruneApply { backend, .. }
                    if active_session_backend(s).is_some_and(|active| active.same_session_scope(backend)))
        })
    }

    pub(super) fn dismiss_confirm(&mut self) {
        self.prune_confirm = None;
    }
}

pub(super) fn active_session_backend(s: &State) -> Option<Backend> {
    if !shortcuts::has_active_session(s) || crate::chat::reader::placement_pending(s) {
        return None;
    }
    if let Some(backend) = s.composer.picker.backend()
        && !backend.workspace.is_empty()
        && !backend.session.is_empty()
    {
        return Some(backend.clone());
    }
    let l = s.screen.launcher()?;
    if l.authentication_required {
        return None;
    }
    let project = l.project.as_ref()?;
    let session_id = workspace::active_session(s)?;
    let mut backend = l.connection.clone()?;
    backend.workspace = project.id.clone();
    backend.session = session_id.to_owned();
    Some(backend)
}

pub(in crate::shell) fn can_compact(s: &State) -> bool {
    active_session_backend(s).is_some() && !s.command_palette.actions.busy_for(s)
}

pub(in crate::shell) fn can_undo(s: &State) -> bool {
    crate::chat::message_actions::has_authoritative_history(s)
        && !s.history_detached
        && active_session_backend(s).is_some()
        && !s.command_palette.actions.busy_for(s)
        && s.messages.iter().any(|m| m.role == "user")
}

pub(in crate::shell) fn can_redo(s: &State) -> bool {
    s.transcript_display.messages.can_restore()
        && active_session_backend(s).is_some()
        && !s.command_palette.actions.busy_for(s)
}

pub(in crate::shell) fn can_prune(s: &State) -> bool {
    active_session_backend(s).is_some()
        && !s.command_palette.actions.busy_for(s)
        && !super::prune_confirm_open(s)
}

pub(super) fn prune_scanning(s: &State) -> bool {
    matches!(
        &s.command_palette.actions.flight,
        Some(Flight::PruneScan { scope, .. }) if s.current_scope(scope)
    )
}

fn handle_unauthorized(s: &mut State, backend: &Backend) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = crate::settings::authentication_required(s, backend);
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = backend;
        crate::platform::pairing::observe(s);
    }
}

fn reload_active(s: &mut State, session_id: &str, tx: &mut Tx) {
    s.revision += 1;
    if s.screen.launcher().is_some() && workspace::active_session(s) == Some(session_id) {
        launcher::reload_session(s, session_id.to_owned(), tx);
    }
}

fn prune_failure(s: &mut State, scope: &Rc<()>, body: String, return_focus: Option<String>) {
    s.transcript_display
        .messages
        .report_session_prune_error(scope, body, return_focus);
}

pub(crate) fn run_compact(s: &mut State, tx: &mut Tx) {
    if !can_compact(s) {
        return;
    }
    let Some(backend) = active_session_backend(s) else {
        return;
    };
    let scope = s.input_scope.clone();
    let session_id = backend.session.clone();
    let req_backend = backend.clone();
    let (done_tx, done_rx) = bounded(1);
    let wake = s.wake.clone();
    platform::spawn(async move {
        let result = req_backend.compact_session().await.map_err(|err| {
            let unauth = is_unauthorized(err.as_ref());
            (err.to_string(), unauth)
        });
        let _ = done_tx.send(result).await;
        wake();
    });
    s.command_palette.actions.flight = Some(Flight::Compact {
        scope,
        backend,
        session_id,
        rx: done_rx,
    });
    tx.instant();
}

pub(crate) fn run_undo(s: &mut State, tx: &mut Tx) {
    if !can_undo(s) {
        return;
    }
    let Some(backend) = active_session_backend(s) else {
        return;
    };
    // Every loaded message in session order, with the body of user prompts: the undo boundary
    // may be any message.
    let messages: Vec<(String, Option<String>)> = s
        .messages
        .iter()
        .map(|m| (m.id.clone(), (m.role == "user").then(|| m.body.clone())))
        .collect();
    if messages.iter().all(|(_, body)| body.is_none()) {
        return;
    }
    let scope = s.input_scope.clone();
    let session_id = backend.session.clone();
    let req_backend = backend.clone();
    let (done_tx, done_rx) = bounded(1);
    let wake = s.wake.clone();
    platform::spawn(async move {
        let result = async {
            let boundary = req_backend
                .staged_revert()
                .await
                .map_err(|err| is_unauthorized(err.as_ref()))?;
            let end = boundary.as_deref().map_or(messages.len(), |revert_id| {
                codenomad_client::history::before_revert(&messages, revert_id, |(id, _)| id)
            });
            let target = messages[..end]
                .iter()
                .rev()
                .find_map(|(id, body)| Some((id, body.as_ref()?)));
            let Some((target_id, target_body)) = target else {
                return Ok(None);
            };
            req_backend
                .stage_message_revert(target_id)
                .await
                .map_err(|err| is_unauthorized(err.as_ref()))?;
            Ok(Some((target_id.clone(), target_body.clone())))
        }
        .await;
        let _ = done_tx.send(result).await;
        wake();
    });
    s.command_palette.actions.flight = Some(Flight::Undo {
        scope,
        backend,
        session_id,
        rx: done_rx,
    });
    tx.instant();
}

pub(crate) fn run_redo(s: &mut State, tx: &mut Tx) {
    if s.command_palette.actions.busy_for(s) {
        return;
    }
    let Some(expected) = s
        .transcript_display
        .messages
        .confirmed_revert()
        .map(str::to_owned)
    else {
        return;
    };
    let Some(backend) = active_session_backend(s) else {
        return;
    };
    let scope = s.input_scope.clone();
    let session_id = backend.session.clone();
    let req_backend = backend.clone();
    let fence = req_backend.history_fence();
    let (done_tx, done_rx) = bounded(1);
    let wake = s.wake.clone();
    platform::spawn(async move {
        let result = async {
            let current = req_backend
                .staged_revert()
                .await
                .map_err(|err| is_unauthorized(err.as_ref()))?;
            if !fence.is_current() {
                return Err(false);
            }
            if current.as_deref() != Some(&expected) {
                return Ok(current);
            }
            req_backend
                .clear_message_revert()
                .await
                .map_err(|err| is_unauthorized(err.as_ref()))?;
            Ok(None)
        }
        .await;
        let _ = done_tx.send(result).await;
        wake();
    });
    s.command_palette.actions.flight = Some(Flight::Redo {
        scope,
        backend,
        session_id,
        rx: done_rx,
    });
    tx.instant();
}

pub(crate) fn run_remove_technical_parts(s: &mut State, return_focus: Option<String>, tx: &mut Tx) {
    if !can_prune(s) {
        return;
    }
    let Some(backend) = active_session_backend(s) else {
        return;
    };
    let scope = s.input_scope.clone();
    let req_backend = backend.clone();
    let (done_tx, done_rx) = bounded(1);
    let wake = s.wake.clone();
    platform::spawn(async move {
        let result = match req_backend.preview_cleanup().await {
            Ok(plan) => Ok(plan),
            Err(err) => {
                if is_unauthorized(err.as_ref()) {
                    Err(PruneScanError::Unauthorized)
                } else if err.downcast_ref::<PruneUnavailable>().is_some() {
                    Err(PruneScanError::Unavailable)
                } else if let Some(blocked) = err.downcast_ref::<PruneBlocked>() {
                    Err(PruneScanError::Blocked(blocked.0.clone()))
                } else {
                    Err(PruneScanError::Failed(err.to_string()))
                }
            }
        };
        let _ = done_tx.send(result).await;
        wake();
    });
    s.command_palette.actions.flight = Some(Flight::PruneScan {
        scope,
        backend,
        return_focus,
        rx: done_rx,
    });
    tx.instant();
}

pub(super) fn cancel_prune(s: &mut State, tx: &mut Tx) {
    if s.command_palette
        .actions
        .prune_confirm
        .as_ref()
        .is_some_and(|c| c.submitting)
    {
        return;
    }
    let target = s
        .command_palette
        .actions
        .prune_confirm
        .take()
        .and_then(|c| c.return_focus);
    if let Some(target) = target {
        tx.return_focus(target, tx.focus_visible());
    }
    tx.instant();
}

pub(super) fn confirm_prune(s: &mut State, tx: &mut Tx) {
    let valid = s
        .command_palette
        .actions
        .prune_confirm
        .as_ref()
        .is_some_and(|c| s.current_scope(&c.scope) && !c.submitting);
    if !valid {
        return;
    }
    let Some(confirm) = s.command_palette.actions.prune_confirm.as_mut() else {
        return;
    };
    let selection = confirm.selection;
    if !confirm.plan.as_ref().is_some_and(|p| p.selected(selection)) {
        return;
    }
    let Some(plan) = confirm.plan.take() else {
        return;
    };
    confirm.submitting = true;
    let scope = confirm.scope.clone();
    let backend = confirm.backend.clone();
    let return_focus = confirm.return_focus.clone();
    let req_backend = backend.clone();
    let (done_tx, done_rx) = bounded(1);
    let wake = s.wake.clone();
    platform::spawn(async move {
        let outcome = req_backend.apply_cleanup(plan, selection).await;
        let _ = done_tx.send(outcome).await;
        wake();
    });
    s.command_palette.actions.cleanups.push(Flight::PruneApply {
        scope,
        backend,
        title: s.chat_title.trim().chars().take(180).collect(),
        return_focus,
        rx: done_rx,
    });
    tx.instant();
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    if let Some(confirm) = s.command_palette.actions.prune_confirm.as_ref()
        && !s.current_scope(&confirm.scope)
    {
        s.command_palette.actions.prune_confirm = None;
        changed = true;
    }

    for cleanup in std::mem::take(&mut s.command_palette.actions.cleanups) {
        changed |= poll_flight(s, tx, cleanup);
    }
    if let Some(flight) = s.command_palette.actions.flight.take() {
        changed |= poll_flight(s, tx, flight);
    }
    if changed {
        tx.instant();
    }
    changed
}

fn poll_flight(s: &mut State, tx: &mut Tx, flight: Flight) -> bool {
    let mut changed = false;
    match flight {
        Flight::Compact {
            scope,
            backend,
            session_id,
            rx,
        } => match rx.try_recv() {
            Ok(Ok(())) => {
                changed = true;
                if s.current_scope(&scope) {
                    reload_active(s, &session_id, tx);
                }
            }
            Ok(Err((message, unauthorized))) => {
                changed = true;
                if unauthorized {
                    handle_unauthorized(s, &backend);
                } else if s.current_scope(&scope) {
                    let loc = crate::settings::app_locale(s);
                    with_locale(loc, || {
                        let detail = if message.trim().is_empty() {
                            t("commands.compactSession.errorFallback").to_owned()
                        } else {
                            message
                        };
                        let body = catalogue::format(
                            loc,
                            "commands.compactSession.alert.message",
                            &[("message", &detail)],
                        );
                        notifications::emit_outcome(
                            s,
                            Category::Settings,
                            Some(t("commands.compactSession.alert.title").to_owned()),
                            body,
                            true,
                        );
                    });
                }
            }
            Err(TryRecvError::Empty) => {
                s.command_palette.actions.flight = Some(Flight::Compact {
                    scope,
                    backend,
                    session_id,
                    rx,
                });
            }
            Err(TryRecvError::Closed) => {
                changed = true;
            }
        },
        Flight::Undo {
            scope,
            backend,
            session_id,
            rx,
        } => match rx.try_recv() {
            Ok(Ok(staged)) => {
                changed = true;
                if s.current_scope(&scope)
                    && let Some((id, text)) = staged
                {
                    s.transcript_display.messages.confirm_revert(Some(id));
                    reload_active(s, &session_id, tx);
                    if s.draft.text.is_empty()
                        && s.composer.draft.attachments.is_empty()
                        && !s.composer.attachments_missing
                        && s.composer.recall.is_none()
                        && !s.composer.device.busy()
                        && !s.composer.editing_locked()
                    {
                        s.composer.exit_shell_mode();
                        s.draft.replace_text(&text);
                        s.composer.draft_was_empty.set(s.draft.text.is_empty());
                        crate::composer::record_undo_prefill(s);
                        s.composer.picker.changed(&s.draft, &s.reads, &s.wake);
                        tx.focus("composer", false);
                        workspace::capture(s);
                    }
                }
            }
            Ok(Err(unauthorized)) => {
                changed = true;
                if unauthorized {
                    handle_unauthorized(s, &backend);
                } else if s.current_scope(&scope) {
                    let loc = crate::settings::app_locale(s);
                    with_locale(loc, || {
                        notifications::emit_outcome(
                            s,
                            Category::Settings,
                            Some(t("commands.undoLastMessage.failed.title").to_owned()),
                            t("commands.undoLastMessage.failed.message").to_owned(),
                            true,
                        );
                    });
                }
            }
            Err(TryRecvError::Empty) => {
                s.command_palette.actions.flight = Some(Flight::Undo {
                    scope,
                    backend,
                    session_id,
                    rx,
                });
            }
            Err(TryRecvError::Closed) => {
                changed = true;
            }
        },
        Flight::Redo {
            scope,
            backend,
            session_id,
            rx,
        } => match rx.try_recv() {
            Ok(Ok(boundary)) => {
                changed = true;
                if s.current_scope(&scope) {
                    let cleared = boundary.is_none();
                    s.transcript_display.messages.confirm_revert(boundary);
                    if cleared {
                        crate::composer::clear_undo_prefill(s);
                    }
                    reload_active(s, &session_id, tx);
                }
            }
            Ok(Err(unauthorized)) => {
                changed = true;
                if s.current_scope(&scope) {
                    s.transcript_display.messages.invalidate_boundary();
                }
                if unauthorized {
                    handle_unauthorized(s, &backend);
                } else if s.current_scope(&scope) {
                    let loc = crate::settings::app_locale(s);
                    with_locale(loc, || {
                        notifications::emit_outcome(
                            s,
                            Category::Settings,
                            Some(t("commands.redoLastMessage.failed.title").to_owned()),
                            t("commands.redoLastMessage.failed.message").to_owned(),
                            true,
                        );
                    });
                }
            }
            Err(TryRecvError::Empty) => {
                s.command_palette.actions.flight = Some(Flight::Redo {
                    scope,
                    backend,
                    session_id,
                    rx,
                });
            }
            Err(TryRecvError::Closed) => {
                changed = true;
            }
        },
        Flight::PruneScan {
            scope,
            backend,
            return_focus,
            rx,
        } => match rx.try_recv() {
            Ok(Ok(plan)) => {
                changed = true;
                if s.current_scope(&scope) {
                    if let Some(plan) = plan.technical.as_ref().filter(|p| p.candidates.is_empty())
                    {
                        let loc = crate::settings::app_locale(s);
                        if plan.skipped > 0 {
                            let skipped = plan.skipped.to_string();
                            let body = catalogue::format(
                                loc,
                                "commands.removeSessionTechnicalParts.scanSkipped",
                                &[("count", &skipped)],
                            );
                            prune_failure(s, &scope, body, return_focus);
                        } else {
                            with_locale(loc, || {
                                notifications::emit(
                                    s,
                                    Category::Settings,
                                    Some(
                                        t("commands.removeSessionTechnicalParts.empty.title")
                                            .to_owned(),
                                    ),
                                    t("commands.removeSessionTechnicalParts.empty.message"),
                                );
                            });
                            if let Some(target) = return_focus {
                                tx.return_focus(target, tx.focus_visible());
                            }
                        }
                    } else if !shortcuts::modal_open(s) {
                        s.command_palette.actions.prune_confirm = Some(Box::new(PruneConfirm {
                            scope,
                            backend,
                            counts: plan
                                .technical
                                .as_ref()
                                .map(|p| (p.reasoning_count, p.tool_count, p.skipped)),
                            older_count: plan.older_count(),
                            plan: Some(plan),
                            selection: CleanupSelection::default(),
                            submitting: false,
                            return_focus,
                        }));
                        tx.focus_when_shown(theme::PRUNE_CANCEL, true);
                        tx.instant();
                    } else if let Some(target) = return_focus {
                        tx.return_focus(target, tx.focus_visible());
                    }
                }
            }
            Ok(Err(err)) => {
                changed = true;
                if matches!(err, PruneScanError::Unauthorized) {
                    handle_unauthorized(s, &backend);
                } else if s.current_scope(&scope) {
                    let loc = crate::settings::app_locale(s);
                    let body = with_locale(loc, || match err {
                        PruneScanError::Blocked(reason) => t(match reason.as_str() {
                            "maintenance_required" => "session.pruning.maintenance_required",
                            "conflict" => "session.pruning.conflict",
                            "not_deletable" => "session.pruning.not_deletable",
                            "unsupported_storage" => "session.pruning.unsupported_storage",
                            _ => "session.pruning.unavailable",
                        })
                        .to_owned(),
                        PruneScanError::Failed(detail) if !detail.trim().is_empty() => detail,
                        _ => t("session.pruning.unavailable").to_owned(),
                    });
                    prune_failure(s, &scope, body, return_focus);
                }
            }
            Err(TryRecvError::Empty) => {
                s.command_palette.actions.flight = Some(Flight::PruneScan {
                    scope,
                    backend,
                    return_focus,
                    rx,
                });
            }
            Err(TryRecvError::Closed) => {
                changed = true;
                if s.current_scope(&scope)
                    && let Some(target) = return_focus
                {
                    tx.return_focus(target, tx.focus_visible());
                }
            }
        },
        Flight::PruneApply {
            scope,
            backend,
            title,
            return_focus,
            rx,
        } => match rx.try_recv() {
            Ok(outcome) => {
                changed = true;
                let current = s.current_scope(&scope);
                if current {
                    s.command_palette.actions.prune_confirm = None;
                }
                let unauthorized = outcome.error.as_deref().is_some_and(|e| is_unauthorized(e));
                // The stream may have returned us to the launcher before the
                // receipt arrives. Keep the deletion result outside that scope.
                let same_session = current
                    || active_session_backend(s)
                        .is_some_and(|active| active.same_session_scope(&backend));
                if same_session
                    || outcome.skipped > 0
                    || outcome.failed > 0
                    || outcome.error.is_some()
                {
                    if same_session
                        && (outcome.trimmed > 0
                            || outcome.pruned > 0
                            || (outcome.error.is_some() && !unauthorized))
                    {
                        crate::chat::message_actions::refresh_after_session_prune(s);
                    }
                    let loc = crate::settings::app_locale(s);
                    let count =
                        |key, n: usize| catalogue::format(loc, key, &[("count", &n.to_string())]);
                    let mut lines = Vec::new();
                    if let Some(err) = outcome.error.as_deref() {
                        let reason = err.downcast_ref::<PruneBlocked>().map(|e| e.0.as_str());
                        lines.push(with_locale(loc, || {
                            t(match reason {
                                _ if outcome.trim_unconfirmed => {
                                    "missions.cleanup.error.unconfirmed"
                                }
                                Some("conflict") => "commands.removeSessionTechnicalParts.changed",
                                Some("maintenance_required") => {
                                    "session.pruning.maintenance_required"
                                }
                                Some("unsupported_storage") => {
                                    "session.pruning.unsupported_storage"
                                }
                                _ => "session.pruning.unavailable",
                            })
                            .to_owned()
                        }));
                    }
                    if outcome.failed > 0 {
                        lines.push(count(
                            if outcome.failed == 1 {
                                "commands.removeSessionTechnicalParts.failed.message.one"
                            } else {
                                "commands.removeSessionTechnicalParts.failed.message.other"
                            },
                            outcome.failed,
                        ));
                    }
                    if outcome.skipped > 0 {
                        lines.push(count(
                            "commands.removeSessionTechnicalParts.scanSkipped",
                            outcome.skipped,
                        ));
                    }
                    if !lines.is_empty() && outcome.trimmed > 0 {
                        lines.insert(
                            0,
                            count(
                                "commands.removeSessionTechnicalParts.trimmed",
                                outcome.trimmed,
                            ),
                        );
                    }
                    let local = !current || unauthorized || outcome.trim_unconfirmed;
                    if !local && (outcome.error.is_some() || outcome.failed > 0) {
                        prune_failure(s, &scope, lines.join("\n"), return_focus);
                    } else {
                        if !lines.is_empty() {
                            let source = if title.is_empty() {
                                backend.session.clone()
                            } else {
                                format!("{title} · {}", backend.session)
                            };
                            notifications::local_error(s, &source, &lines.join("\n"));
                        } else if outcome.trimmed == 0 && outcome.pruned == 0 {
                            with_locale(loc, || {
                                notifications::emit(
                                    s,
                                    Category::Settings,
                                    None,
                                    t("commands.removeSessionTechnicalParts.empty.title"),
                                );
                            });
                        }
                        if current && let Some(target) = return_focus {
                            tx.return_focus(target, tx.focus_visible());
                        }
                    }
                }
                if unauthorized {
                    handle_unauthorized(s, &backend);
                }
            }
            Err(TryRecvError::Empty) => {
                s.command_palette.actions.cleanups.push(Flight::PruneApply {
                    scope,
                    backend,
                    title,
                    return_focus,
                    rx,
                });
            }
            Err(TryRecvError::Closed) => {
                changed = true;
                if s.current_scope(&scope) {
                    s.command_palette.actions.prune_confirm = None;
                    if let Some(target) = return_focus {
                        tx.return_focus(target, tx.focus_visible());
                    }
                }
            }
        },
    }
    changed
}

pub(super) fn prune_confirm_overlay(s: &State) -> Option<rune::El> {
    let confirm = s.command_palette.actions.prune_confirm.as_ref()?;
    if !s.current_scope(&confirm.scope) {
        return None;
    }
    let render_locale = locale();
    let scope = confirm.scope.clone();
    let choice = confirm.selection;
    let checkbox = |key: &'static str,
                    label: String,
                    checked: bool,
                    enabled: bool,
                    toggle: fn(&mut CleanupSelection)| {
        rune_theme_codenomad::selection_controls::Checkbox::setting_row(label, checked)
            .disabled(confirm.submitting || !enabled)
            .on_toggle_tx(crate::screen::action_tx(&scope, move |s, tx| {
                if let Some(c) = s.command_palette.actions.prune_confirm.as_mut()
                    && !c.submitting
                    && enabled
                {
                    toggle(&mut c.selection);
                    tx.instant();
                }
            }))
            .build()
            .key(key)
    };
    let label = |key: &'static str, count: Option<usize>| match count {
        Some(count) => format!("{} ({count})", t(key)),
        None => t(key).to_owned(),
    };
    let reasoning = confirm.counts.map(|v| v.0);
    let tools = confirm.counts.map(|v| v.1);
    let options = [
        checkbox(
            "prune-reasoning",
            label("commands.removeSessionTechnicalParts.reasoning", reasoning),
            choice.reasoning,
            reasoning != Some(0),
            |c| c.reasoning = !c.reasoning,
        ),
        checkbox(
            "prune-tools",
            label("commands.removeSessionTechnicalParts.tools", tools),
            choice.tools,
            tools != Some(0),
            |c| c.tools = !c.tools,
        ),
        checkbox(
            "prune-older",
            label("commands.removeSessionTechnicalParts.older", None),
            choice.older,
            confirm.older_count > 0,
            |c| c.older = !c.older,
        ),
    ];
    let message = if choice.older {
        catalogue::format(
            render_locale,
            "commands.removeSessionTechnicalParts.confirm.message",
            &[("count", &confirm.older_count.to_string())],
        )
    } else if let Some((_, _, skipped)) = confirm.counts.filter(|v| v.2 > 0) {
        catalogue::format(
            render_locale,
            "commands.removeSessionTechnicalParts.scanSkipped",
            &[("count", &skipped.to_string())],
        )
    } else {
        String::new()
    };
    Some(theme::prune_confirm_dialog(
        t("commands.removeSessionTechnicalParts.confirm.title"),
        options,
        confirm.plan.as_ref().is_some_and(|p| p.selected(choice)),
        &message,
        t("alertDialog.actions.cancel"),
        t("commands.removeSessionTechnicalParts.confirm.label"),
        confirm.submitting,
        s.command_palette.viewport,
        {
            let scope = scope.clone();
            move |s: &mut State, event, tx| {
                s.current_scope(&scope)
                    && with_locale(render_locale, || super::handle_key(s, event, tx))
            }
        },
        crate::screen::action_tx(&scope, move |s, tx| {
            with_locale(render_locale, || cancel_prune(s, tx));
        }),
        crate::screen::action_tx(&scope, move |s, tx| {
            with_locale(render_locale, || confirm_prune(s, tx));
        }),
    ))
}
