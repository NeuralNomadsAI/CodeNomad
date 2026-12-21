use super::{Flight, active_session_backend, can_compact, can_undo};
use crate::{
    State,
    backend::Backend,
    launcher, platform,
    shell::{
        handle_unauthorized,
        notifications::{self, Category},
    },
    strings::{t, with_locale},
    workspace,
};
use codenomad_client::{Receiver, TryRecvError, bounded, session_actions::is_unauthorized};
use rune::Tx;
use rune_theme_codenomad::catalogue;
use std::rc::Rc;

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
    let undo = crate::chat::message_actions::undo_last(s, &backend, bounded(1));
    let scope = s.input_scope.clone();
    let session_id = backend.session.clone();
    let (done_tx, done_rx) = bounded(1);
    let wake = s.wake.clone();
    platform::spawn(async move {
        let result = undo.await.map_err(|err| is_unauthorized(err.as_ref()));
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
    let (cancel, cancelled) = bounded(1);
    s.transcript_display.messages.track_revert_read(cancel);
    let (done_tx, done_rx) = bounded(1);
    let wake = s.wake.clone();
    platform::spawn(async move {
        let result = async {
            let current =
                crate::chat::message_actions::read_revert(&req_backend, &fence, &cancelled)
                    .await
                    .map_err(|err| is_unauthorized(err.as_ref()))?;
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

pub(super) fn poll_compact(
    s: &mut State,
    tx: &mut Tx,
    scope: Rc<()>,
    backend: Backend,
    session_id: String,
    rx: Receiver<Result<(), (String, bool)>>,
) -> bool {
    match rx.try_recv() {
        Ok(Ok(())) => {
            if s.current_scope(&scope) {
                reload_active(s, &session_id, tx);
            }
            true
        }
        Ok(Err((message, unauthorized))) => {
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
            true
        }
        Err(TryRecvError::Empty) => {
            s.command_palette.actions.flight = Some(Flight::Compact {
                scope,
                backend,
                session_id,
                rx,
            });
            false
        }
        Err(TryRecvError::Closed) => true,
    }
}

pub(super) fn poll_undo(
    s: &mut State,
    tx: &mut Tx,
    scope: Rc<()>,
    backend: Backend,
    session_id: String,
    rx: Receiver<Result<Option<(String, String)>, bool>>,
) -> bool {
    match rx.try_recv() {
        Ok(Ok(staged)) => {
            if s.current_scope(&scope)
                && let Some((id, text)) = staged
            {
                s.transcript_display.messages.confirm_revert(Some(id));
                reload_active(s, &session_id, tx);
                if s.draft.text.is_empty()
                    && s.composer.draft.attachments.is_empty()
                    && !s.composer.attachments_missing
                    && !crate::composer::recall::is_active(s)
                    && !s.composer.device.busy()
                    && !s.composer.editing_locked()
                {
                    s.composer.exit_shell_mode();
                    s.draft.replace_text(&text);
                    s.composer.draft_was_empty.set(s.draft.text.is_empty());
                    crate::composer::record_undo_prefill(s);
                    s.composer
                        .picker
                        .changed(&s.draft, &s.composer.draft, &s.reads, &s.wake);
                    tx.focus("composer", false);
                    workspace::capture(s);
                }
            }
            true
        }
        Ok(Err(unauthorized)) => {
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
            true
        }
        Err(TryRecvError::Empty) => {
            s.command_palette.actions.flight = Some(Flight::Undo {
                scope,
                backend,
                session_id,
                rx,
            });
            false
        }
        Err(TryRecvError::Closed) => true,
    }
}

pub(super) fn poll_redo(
    s: &mut State,
    tx: &mut Tx,
    scope: Rc<()>,
    backend: Backend,
    session_id: String,
    rx: Receiver<Result<Option<String>, bool>>,
) -> bool {
    match rx.try_recv() {
        Ok(Ok(boundary)) => {
            if s.current_scope(&scope) {
                let cleared = boundary.is_none();
                s.transcript_display.messages.confirm_revert(boundary);
                if cleared {
                    crate::composer::clear_undo_prefill(s);
                }
                reload_active(s, &session_id, tx);
            }
            true
        }
        Ok(Err(unauthorized)) => {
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
            true
        }
        Err(TryRecvError::Empty) => {
            s.command_palette.actions.flight = Some(Flight::Redo {
                scope,
                backend,
                session_id,
                rx,
            });
            false
        }
        Err(TryRecvError::Closed) => true,
    }
}
