//! A transfer belongs to the conversation that opened the dialog, including while
//! the native save picker is open. Dropping the read also cancels a queued permit.
use super::{actions::active_session_backend, blocked_by_higher_modal, restore_focus};
use crate::{State, backend::Backend, platform, screen, strings::t};
use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded, history, session_transfer::SessionTransferError,
};
use rune::{El, Key, KeyEvent, Mods, Tx};
use rune_theme_codenomad::{
    button::{Button, confirm_footer},
    feedback, loading,
    selection_controls::Checkbox,
    shell::command_palette as theme,
    window_frame::CenteredDialog,
};
use std::rc::Rc;

const DIALOG: &str = "session-export-dialog";
const CANCEL: &str = "session-export-cancel";
const CONFIRM: &str = "session-export-confirm";
const SAVE_ERROR: &str = "instanceShell.rightPanel.toast.saveError";

enum Phase {
    Choose,
    Reading {
        _cancel: Sender<()>,
        result: Receiver<history::Result<Vec<u8>>>,
    },
    #[cfg(not(target_arch = "wasm32"))]
    Picking(Rc<()>),
    #[cfg(not(target_arch = "wasm32"))]
    Writing(Receiver<bool>),
    #[cfg(target_arch = "wasm32")]
    Ready(Vec<u8>),
    Failed(&'static str),
}

pub(super) struct Dialog {
    scope: Rc<()>,
    backend: Backend,
    return_focus: Option<String>,
    sanitize: bool,
    phase: Phase,
}

fn target(s: &State) -> Option<Backend> {
    let backend = active_session_backend(s)?;
    (!blocked_by_higher_modal(s)
        && !backend.client.attestation_revoked()
        && (s.workspace.is_none()
            || crate::workspace::active_session(s) == Some(backend.session.as_str())))
    .then_some(backend)
}

pub(super) fn available(s: &State) -> bool {
    platform::attachment_export_available()
        && !s.command_palette.actions.busy_for(s)
        && target(s).is_some()
}

pub(super) fn open(s: &mut State, return_focus: Option<String>, tx: &mut Tx) {
    let Some(backend) = target(s) else {
        restore_focus(return_focus, tx);
        return;
    };
    s.command_palette.export = Some(Box::new(Dialog {
        scope: s.input_scope.clone(),
        backend,
        return_focus,
        sanitize: true,
        phase: Phase::Choose,
    }));
    tx.focus_when_shown(CANCEL, true);
}

impl Dialog {
    fn current(&self, s: &State) -> bool {
        s.current_scope(&self.scope)
            && target(s).is_some_and(|b| self.backend.same_session_scope(&b))
    }

    fn choosing(&self) -> bool {
        matches!(self.phase, Phase::Choose | Phase::Failed(_))
    }

    fn saving(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if matches!(self.phase, Phase::Picking(_) | Phase::Writing(_)) {
            return true;
        }
        false
    }

    fn filename(&self) -> &'static str {
        if self.sanitize {
            "codenomad-session-redacted.json"
        } else {
            "codenomad-session.json"
        }
    }

    pub(super) fn view(&self, s: &State) -> El {
        let warning = t(if self.sanitize {
            "commands.exportSession.partial"
        } else {
            "commands.exportSession.sensitive"
        });
        let choice = Checkbox::setting_row(t("commands.exportSession.redact"), self.sanitize)
            .description(warning)
            .disabled(!self.choosing())
            .on_toggle(screen::action(&self.scope, |s| {
                if let Some(dialog) = s.command_palette.export.as_mut().filter(|d| d.choosing()) {
                    dialog.sanitize = !dialog.sanitize;
                    dialog.phase = Phase::Choose;
                }
            }))
            .build()
            .key("session-export-redact");
        let status = match self.phase {
            Phase::Failed(key) => Some(feedback::inline_error(t(key)).key("session-export-error")),
            Phase::Reading { .. } => Some(loading::status(t("commands.exportSession.preparing"))),
            _ => None,
        };
        let cancel = Button::secondary(t("alertDialog.actions.cancel"))
            .key(CANCEL)
            .autofocus(true)
            .disabled(self.saving())
            .on_press_tx(screen::action_tx(&self.scope, dismiss))
            .build();
        let label = match self.phase {
            #[cfg(target_arch = "wasm32")]
            Phase::Ready(_) => "commands.exportSession.download",
            _ => "commands.exportSession.confirm",
        };
        let confirm = Button::primary(t(label))
            .key(CONFIRM)
            .disabled(self.saving() || matches!(self.phase, Phase::Reading { .. }))
            .on_press_tx(screen::action_tx(&self.scope, submit))
            .build();
        let panel = theme::session_action_panel(
            DIALOG,
            t("commands.exportSession.label"),
            s.command_palette.viewport,
            [choice, feedback::inline_alert(warning)]
                .into_iter()
                .chain(status),
            confirm_footer(cancel, confirm),
        );
        CenteredDialog::alert(DIALOG, panel)
            .close_disabled(self.saving())
            .on_close_tx(screen::action_tx(&self.scope, dismiss))
            .build()
    }
}

fn close(s: &mut State, tx: &mut Tx) {
    if let Some(dialog) = s.command_palette.export.take() {
        restore_focus(dialog.return_focus, tx);
        tx.instant();
    }
}

fn dismiss(s: &mut State, tx: &mut Tx) {
    if s.command_palette
        .export
        .as_ref()
        .is_some_and(|d| !d.saving())
    {
        close(s, tx);
    }
}

pub(super) fn handle_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key != Key::Escape || event.mods != Mods::default() {
        return false;
    }
    if !tx.key_repeat() {
        dismiss(s, tx);
    }
    true
}

fn submit(s: &mut State, tx: &mut Tx) {
    if !s
        .command_palette
        .export
        .as_ref()
        .is_some_and(|d| d.current(s))
    {
        return;
    }
    let Some(dialog) = s.command_palette.export.as_mut() else {
        return;
    };
    // Keep the browser download in a user gesture, even after a slow remote read.
    #[cfg(target_arch = "wasm32")]
    if let Phase::Ready(bytes) = &dialog.phase {
        if platform::download_file(dialog.filename(), bytes).is_err() {
            dialog.phase = Phase::Failed(SAVE_ERROR);
        } else {
            close(s, tx);
        }
        return;
    }
    if !dialog.choosing() {
        return;
    }
    let (cancel, cancelled) = bounded(1);
    let (out, result) = bounded(1);
    let backend = dialog.backend.clone();
    let sanitize = dialog.sanitize;
    let reads = s.reads.clone();
    let wake = s.wake.clone();
    dialog.phase = Phase::Reading {
        _cancel: cancel,
        result,
    };
    tx.focus(CANCEL, true);
    platform::spawn(async move {
        let Some(_permit) = reads.visible(&cancelled).await else {
            return;
        };
        if let Some(reply) =
            platform::reads::cancellable(&cancelled, backend.export_session(sanitize)).await
            && out.send(reply).await.is_ok()
        {
            wake();
        }
    });
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(dialog) = s.command_palette.export.as_ref() else {
        return false;
    };
    if !dialog.current(s) {
        s.command_palette.export = None;
        return true;
    }
    let next = match &dialog.phase {
        Phase::Reading { result, .. } => match result.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Closed) => Phase::Failed("commands.exportSession.failed"),
            Ok(Err(err)) => match err.downcast_ref::<SessionTransferError>() {
                Some(SessionTransferError::Unauthorized) => {
                    let backend = dialog.backend.clone();
                    close(s, tx);
                    crate::shell::handle_unauthorized(s, &backend);
                    return true;
                }
                Some(SessionTransferError::Forbidden(_)) => {
                    Phase::Failed("filesPanel.error.accessDenied")
                }
                Some(SessionTransferError::TooLarge) => {
                    Phase::Failed("commands.exportSession.tooLarge")
                }
                Some(SessionTransferError::Unavailable) => {
                    Phase::Failed("commands.exportSession.unavailable")
                }
                Some(
                    SessionTransferError::SessionUnavailable
                    | SessionTransferError::WorkspaceUnavailable,
                ) => Phase::Failed("history.sessionUnavailable"),
                _ => Phase::Failed("commands.exportSession.failed"),
            },
            #[cfg(not(target_arch = "wasm32"))]
            Ok(Ok(bytes)) => pick_file(tx, dialog.filename(), bytes),
            #[cfg(target_arch = "wasm32")]
            Ok(Ok(bytes)) => {
                tx.focus_when_shown(CONFIRM, true);
                Phase::Ready(bytes)
            }
        },
        #[cfg(not(target_arch = "wasm32"))]
        Phase::Writing(result) => match result.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Ok(true) => {
                close(s, tx);
                return true;
            }
            _ => Phase::Failed(SAVE_ERROR),
        },
        _ => return false,
    };
    if let Some(dialog) = s.command_palette.export.as_mut() {
        dialog.phase = next;
    }
    true
}

#[cfg(not(target_arch = "wasm32"))]
fn pick_file(tx: &mut Tx, name: &str, bytes: Vec<u8>) -> Phase {
    let token = Rc::new(());
    let request = token.clone();
    tx.pick_save_file(
        rune::file_dialog::FileDialogOptions {
            file_name: Some(name.into()),
            ..Default::default()
        },
        move |s: &mut State, result, tx| {
            let Some(dialog) = s.command_palette.export.as_ref() else {
                return;
            };
            if !matches!(&dialog.phase, Phase::Picking(id) if Rc::ptr_eq(id, &request))
                || !dialog.current(s)
            {
                return;
            }
            let phase = match result {
                Ok(Some(file)) => Phase::Writing(platform::write_picked_file(
                    file,
                    bytes.into(),
                    s.wake.clone(),
                )),
                Ok(None) => return close(s, tx),
                Err(_) => Phase::Failed(SAVE_ERROR),
            };
            if let Some(dialog) = s.command_palette.export.as_mut() {
                dialog.phase = phase;
            }
        },
    );
    Phase::Picking(token)
}
