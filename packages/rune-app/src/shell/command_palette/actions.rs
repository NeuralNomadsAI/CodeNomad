//! Scoped async session actions triggered from the Command Palette and global hotkeys:
//! compact, undo, redo, and session-wide tool/reasoning pruning.
use crate::{
    Phase, State,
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
    message_actions::{PrunePreview, PruneUnavailable},
    session_actions::is_unauthorized,
};
use rune::Tx;
use rune_theme_codenomad::{catalogue, shell::command_palette as theme};
use std::rc::Rc;

pub(super) struct PruneConfirm {
    pub scope: Rc<()>,
    backend: Backend,
    session_id: String,
    previews: Vec<PrunePreview>,
    pub tool_count: usize,
    pub reasoning_count: usize,
    pub submitting: bool,
    pub return_focus: Option<String>,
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
        rx: Receiver<Result<Option<String>, bool>>,
    },
    Redo {
        scope: Rc<()>,
        backend: Backend,
        session_id: String,
        rx: Receiver<Result<(), bool>>,
    },
    PruneScan {
        scope: Rc<()>,
        backend: Backend,
        session_id: String,
        return_focus: Option<String>,
        rx: Receiver<Result<Vec<PrunePreview>, bool>>,
    },
    PruneApply {
        scope: Rc<()>,
        backend: Backend,
        session_id: String,
        return_focus: Option<String>,
        rx: Receiver<(usize, usize, bool)>,
    },
}

#[derive(Default)]
pub(super) struct Host {
    flight: Option<Flight>,
    pub prune_confirm: Option<Box<PruneConfirm>>,
}

impl Host {
    pub(super) fn busy(&self) -> bool {
        self.flight.is_some()
    }

    pub(super) fn dismiss_confirm(&mut self) {
        self.prune_confirm = None;
    }
}

pub(super) fn active_session_backend(s: &State) -> Option<Backend> {
    if !shortcuts::has_active_session(s) {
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

pub(super) fn can_compact(s: &State) -> bool {
    active_session_backend(s).is_some() && !s.command_palette.actions.busy()
}

pub(super) fn can_undo(s: &State) -> bool {
    active_session_backend(s).is_some()
        && !s.command_palette.actions.busy()
        && s.messages.iter().any(|m| m.role == "user")
}

pub(super) fn can_redo(s: &State) -> bool {
    active_session_backend(s).is_some() && !s.command_palette.actions.busy()
}

pub(super) fn can_prune(s: &State) -> bool {
    active_session_backend(s).is_some()
        && !s.command_palette.actions.busy()
        && s.phase != Phase::Streaming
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
    let user_messages: Vec<(String, String)> = s
        .messages
        .iter()
        .filter(|m| m.role == "user")
        .map(|m| (m.id.clone(), m.body.clone()))
        .collect();
    if user_messages.is_empty() {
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
            let target = user_messages.iter().rev().find(|(id, _)| {
                boundary
                    .as_deref()
                    .is_none_or(|revert_id| id.as_str() < revert_id)
            });
            let Some((target_id, target_body)) = target else {
                return Ok(None);
            };
            req_backend
                .stage_message_revert(target_id)
                .await
                .map_err(|err| is_unauthorized(err.as_ref()))?;
            Ok(Some(target_body.clone()))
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
    if !can_redo(s) {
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
        let result = req_backend
            .clear_message_revert()
            .await
            .map_err(|err| is_unauthorized(err.as_ref()));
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
    if !can_prune(s) || s.command_palette.actions.prune_confirm.is_some() {
        return;
    }
    let Some(backend) = active_session_backend(s) else {
        return;
    };
    let assistant_ids: Vec<String> = s
        .messages
        .iter()
        .filter(|m| m.role == "assistant" && m.completed)
        .map(|m| m.id.clone())
        .collect();
    if assistant_ids.is_empty() {
        let loc = crate::settings::app_locale(s);
        with_locale(loc, || {
            notifications::emit(
                s,
                Category::Settings,
                Some(t("commands.removeSessionTechnicalParts.empty.title").to_owned()),
                t("commands.removeSessionTechnicalParts.empty.message"),
            );
        });
        return;
    }
    let scope = s.input_scope.clone();
    let session_id = backend.session.clone();
    let req_backend = backend.clone();
    let (done_tx, done_rx) = bounded(1);
    let wake = s.wake.clone();
    platform::spawn(async move {
        let mut previews = Vec::new();
        let mut unauthorized = false;
        for id in assistant_ids {
            match req_backend.preview_message_prune(&id).await {
                Ok(preview) => {
                    let (tools, reasoning) = preview.counts();
                    if tools + reasoning > 0 {
                        previews.push(preview);
                    }
                }
                Err(err) => {
                    if is_unauthorized(err.as_ref()) {
                        unauthorized = true;
                        break;
                    }
                    if err.downcast_ref::<PruneUnavailable>().is_some() {
                        break;
                    }
                }
            }
        }
        let result = if unauthorized {
            Err(true)
        } else {
            Ok(previews)
        };
        let _ = done_tx.send(result).await;
        wake();
    });
    s.command_palette.actions.flight = Some(Flight::PruneScan {
        scope,
        backend,
        session_id,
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
    confirm.submitting = true;
    let scope = confirm.scope.clone();
    let backend = confirm.backend.clone();
    let session_id = confirm.session_id.clone();
    let return_focus = confirm.return_focus.clone();
    let previews = std::mem::take(&mut confirm.previews);
    let req_backend = backend.clone();
    let (done_tx, done_rx) = bounded(1);
    let wake = s.wake.clone();
    platform::spawn(async move {
        let mut succeeded = 0usize;
        let mut failed = 0usize;
        let mut unauthorized = false;
        for preview in previews {
            match req_backend.prune_message(preview).await {
                Ok(()) => succeeded += 1,
                Err(err) => {
                    if is_unauthorized(err.as_ref()) {
                        unauthorized = true;
                        break;
                    }
                    failed += 1;
                }
            }
        }
        let _ = done_tx.send((succeeded, failed, unauthorized)).await;
        wake();
    });
    s.command_palette.actions.flight = Some(Flight::PruneApply {
        scope,
        backend,
        session_id,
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

    let Some(flight) = s.command_palette.actions.flight.take() else {
        return changed;
    };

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
            Ok(Ok(restored_text)) => {
                changed = true;
                if s.current_scope(&scope) {
                    reload_active(s, &session_id, tx);
                    if let Some(text) = restored_text
                        && s.draft.text.is_empty()
                        && s.composer.draft.attachments.is_empty()
                    {
                        s.composer.exit_shell_mode();
                        s.draft.replace_text(&text);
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
            Ok(Ok(())) => {
                changed = true;
                if s.current_scope(&scope) {
                    reload_active(s, &session_id, tx);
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
            session_id,
            return_focus,
            rx,
        } => match rx.try_recv() {
            Ok(Ok(previews)) => {
                changed = true;
                if s.current_scope(&scope) {
                    let (tool_count, reasoning_count) =
                        previews.iter().fold((0usize, 0usize), |(t_acc, r_acc), p| {
                            let (tools, reasoning) = p.counts();
                            (t_acc + tools, r_acc + reasoning)
                        });
                    if tool_count + reasoning_count == 0 {
                        let loc = crate::settings::app_locale(s);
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
                    } else {
                        s.command_palette.actions.prune_confirm = Some(Box::new(PruneConfirm {
                            scope,
                            backend,
                            session_id,
                            previews,
                            tool_count,
                            reasoning_count,
                            submitting: false,
                            return_focus,
                        }));
                        tx.focus_when_shown(theme::PRUNE_CANCEL, true);
                        tx.instant();
                    }
                }
            }
            Ok(Err(unauthorized)) => {
                changed = true;
                if unauthorized {
                    handle_unauthorized(s, &backend);
                }
            }
            Err(TryRecvError::Empty) => {
                s.command_palette.actions.flight = Some(Flight::PruneScan {
                    scope,
                    backend,
                    session_id,
                    return_focus,
                    rx,
                });
            }
            Err(TryRecvError::Closed) => {
                changed = true;
            }
        },
        Flight::PruneApply {
            scope,
            backend,
            session_id,
            return_focus,
            rx,
        } => match rx.try_recv() {
            Ok((succeeded, failed, unauthorized)) => {
                changed = true;
                s.command_palette.actions.prune_confirm = None;
                if unauthorized {
                    handle_unauthorized(s, &backend);
                } else if s.current_scope(&scope) {
                    if succeeded > 0 {
                        reload_active(s, &session_id, tx);
                    }
                    if failed > 0 {
                        let loc = crate::settings::app_locale(s);
                        with_locale(loc, || {
                            let key = if failed == 1 {
                                "commands.removeSessionTechnicalParts.failed.message.one"
                            } else {
                                "commands.removeSessionTechnicalParts.failed.message.other"
                            };
                            let count = failed.to_string();
                            let body = catalogue::format(loc, key, &[("count", &count)]);
                            notifications::emit_outcome(
                                s,
                                Category::Settings,
                                Some(
                                    t("commands.removeSessionTechnicalParts.failed.title")
                                        .to_owned(),
                                ),
                                body,
                                true,
                            );
                        });
                    }
                    if let Some(target) = return_focus {
                        tx.return_focus(target, tx.focus_visible());
                    }
                }
            }
            Err(TryRecvError::Empty) => {
                s.command_palette.actions.flight = Some(Flight::PruneApply {
                    scope,
                    backend,
                    session_id,
                    return_focus,
                    rx,
                });
            }
            Err(TryRecvError::Closed) => {
                changed = true;
                s.command_palette.actions.prune_confirm = None;
            }
        },
    }

    if changed {
        tx.instant();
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
    let tools = confirm.tool_count.to_string();
    let reasoning = confirm.reasoning_count.to_string();
    let message = catalogue::format(
        render_locale,
        "commands.removeSessionTechnicalParts.confirm.message",
        &[("toolCount", &tools), ("reasoningCount", &reasoning)],
    );
    Some(theme::prune_confirm_dialog(
        t("commands.removeSessionTechnicalParts.confirm.title"),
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
