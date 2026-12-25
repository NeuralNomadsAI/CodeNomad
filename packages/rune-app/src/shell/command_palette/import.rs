//! "Import a conversation…": the chosen JSON file goes to the current project and the
//! conversation opens. The server decides what it keeps of the file.
use super::{
    commands::{Category, CommandItem},
    restore_focus,
};
use crate::{
    State,
    backend::Backend,
    platform, screen,
    shell::{blocked_by_higher_modal, launcher_replaces_project},
    strings::t,
};
use codenomad_client::{
    Receiver, TryRecvError, bounded, history,
    session_transfer::{MAX_SESSION_EXPORT_BYTES, SessionTransferError},
};
use rune::{El, Key, KeyEvent, Mods, Tx, file_dialog::FileHandle};
use rune_theme_codenomad::{
    button::{Button, confirm_footer},
    feedback, loading,
    shell::command_palette as theme,
    window_frame::CenteredDialog,
};
use std::rc::Rc;

const DIALOG: &str = "session-import-dialog";
const CANCEL: &str = "session-import-cancel";
const CONFIRM: &str = "session-import-confirm";

/// `Err` is a file this side could not send.
type Reply = Result<history::Result<String>, &'static str>;

enum Phase {
    Sending(Receiver<Reply>),
    /// The conversation is on the server: what to say, and its ID when this project can open it.
    Present {
        session: Option<String>,
        message: &'static str,
    },
    Failed(&'static str),
}

pub(super) struct Dialog {
    scope: Rc<()>,
    backend: Backend,
    return_focus: Option<String>,
    phase: Phase,
}

/// The current project's connection, when its server can import.
fn project(s: &State) -> Option<Backend> {
    if launcher_replaces_project(s) {
        return None;
    }
    let launcher = s.screen.launcher()?;
    let connection = launcher.connection.as_ref()?;
    let project = launcher.project.as_ref()?;
    (!connection.client.attestation_revoked() && connection.client.supports("session-import")).then(
        || {
            let mut backend = connection.clone();
            backend.workspace = project.id.clone();
            backend
        },
    )
}

fn same_project(s: &State, bound: &Backend) -> bool {
    project(s).is_some_and(|current| {
        current.base == bound.base
            && current.workspace == bound.workspace
            && current.client.same_connection(&bound.client)
    })
}

/// Listed only where the current project's server can import.
pub(super) fn command(s: &State) -> Option<CommandItem> {
    (!blocked_by_higher_modal(s) && project(s).is_some()).then(|| CommandItem {
        id: "import-session",
        label: t("commands.importSession.label").into(),
        description: None,
        keywords: t("commands.importSession.keywords").into(),
        context: None,
        category: Category::Session,
        shortcut_id: None,
        disabled: false,
    })
}

/// Opens the file picker; nothing shows until a file is chosen.
pub(super) fn open(s: &mut State, return_focus: Option<String>, tx: &mut Tx) {
    let Some(backend) = project(s) else {
        restore_focus(return_focus, tx);
        return;
    };
    let scope = s.input_scope.clone();
    let title = t("commands.importSession.label");
    let options = rune::file_dialog::FileDialogOptions {
        title: title.into(),
        // Android's picker accepts MIME types; the other hosts accept extensions.
        filters: vec![(
            title.into(),
            vec![if cfg!(target_os = "android") {
                "application/json".into()
            } else {
                "json".into()
            }],
        )],
        ..Default::default()
    };
    tx.pick_file(options, move |s: &mut State, result, tx| {
        if !s.current_scope(&scope) || !same_project(s, &backend) {
            return;
        }
        let phase = match result {
            Ok(Some(file)) => send(s, backend.clone(), file),
            Ok(None) => return restore_focus(return_focus, tx),
            Err(_) => Phase::Failed("commands.importSession.failed"),
        };
        s.command_palette.import = Some(Box::new(Dialog {
            scope,
            backend,
            return_focus,
            phase,
        }));
        tx.focus_when_shown(CANCEL, true);
    });
}

fn send(s: &State, backend: Backend, file: FileHandle) -> Phase {
    let (out, result) = bounded(1);
    let wake = s.wake.clone();
    platform::spawn(async move {
        use platform::device_picker::{Error, read_picked};
        let reply = match read_picked(file, MAX_SESSION_EXPORT_BYTES).await {
            Ok(bytes) => Ok(backend.import_session(bytes.to_vec()).await),
            Err(Error::TooLarge | Error::Limit) => Err("commands.importSession.tooLarge"),
            Err(Error::Unreadable) => Err("commands.importSession.failed"),
        };
        if out.send(reply).await.is_ok() {
            wake();
        }
    });
    Phase::Sending(result)
}

impl Dialog {
    fn sending(&self) -> bool {
        matches!(self.phase, Phase::Sending(_))
    }

    fn openable(&self) -> Option<&str> {
        match &self.phase {
            Phase::Present { session, .. } => session.as_deref(),
            _ => None,
        }
    }

    pub(super) fn view(&self, s: &State) -> El {
        let status = match self.phase {
            Phase::Sending(_) => loading::status(t("commands.importSession.importing")),
            Phase::Present { message, .. } => {
                feedback::inline_alert(t(message)).key("session-import-present")
            }
            Phase::Failed(key) => feedback::inline_error(t(key)).key("session-import-error"),
        };
        let cancel = Button::secondary(t("alertDialog.actions.cancel"))
            .key(CANCEL)
            .autofocus(true)
            .disabled(self.sending())
            .on_press_tx(screen::action_tx(&self.scope, dismiss))
            .build();
        let label = if self.openable().is_some() {
            "commands.importSession.open"
        } else {
            "commands.importSession.choose"
        };
        let confirm = Button::primary(t(label))
            .key(CONFIRM)
            .disabled(self.sending())
            .on_press_tx(screen::action_tx(&self.scope, submit))
            .build();
        let panel = theme::session_action_panel(
            DIALOG,
            t("commands.importSession.label"),
            s.command_palette.viewport,
            [status],
            confirm_footer(cancel, confirm),
        );
        CenteredDialog::alert(DIALOG, panel)
            .close_disabled(self.sending())
            .on_close_tx(screen::action_tx(&self.scope, dismiss))
            .build()
    }
}

fn dismiss(s: &mut State, tx: &mut Tx) {
    if let Some(dialog) = s.command_palette.import.take_if(|d| !d.sending()) {
        restore_focus(dialog.return_focus, tx);
        tx.instant();
    }
}

fn submit(s: &mut State, tx: &mut Tx) {
    // Like a click on a listed conversation, Open does nothing while another load runs.
    let busy = !crate::launcher::can_change_session(s)
        || s.screen.launcher().is_some_and(|l| !l.can_select_session());
    let Some(dialog) = s
        .command_palette
        .import
        .take_if(|d| !d.sending() && (d.openable().is_none() || !busy))
    else {
        return;
    };
    let session = dialog.openable().map(str::to_owned);
    match session {
        Some(session) => crate::launcher::choose_destination(s, session, None, tx),
        None => open(s, dialog.return_focus, tx),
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

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(dialog) = s.command_palette.import.as_ref() else {
        return false;
    };
    if !s.current_scope(&dialog.scope) || !same_project(s, &dialog.backend) {
        s.command_palette.import = None;
        return true;
    }
    let Phase::Sending(result) = &dialog.phase else {
        return false;
    };
    let next = match result.try_recv() {
        Err(TryRecvError::Empty) => return false,
        Err(TryRecvError::Closed) => Phase::Failed("commands.importSession.failed"),
        Ok(Err(key)) => Phase::Failed(key),
        Ok(Ok(Ok(session))) => {
            s.command_palette.import = None;
            crate::launcher::choose_destination(s, session, None, tx);
            return true;
        }
        Ok(Ok(Err(error))) => match error.downcast_ref::<SessionTransferError>() {
            Some(SessionTransferError::AlreadyPresent { session, openable }) => Phase::Present {
                session: openable.then(|| session.clone()),
                message: if *openable {
                    "commands.importSession.present"
                } else {
                    "commands.importSession.presentElsewhere"
                },
            },
            Some(SessionTransferError::Unrecorded { session }) => Phase::Present {
                session: Some(session.clone()),
                message: "commands.importSession.unrecorded",
            },
            Some(SessionTransferError::Unauthorized) => {
                let backend = dialog.backend.clone();
                s.command_palette.import = None;
                crate::shell::handle_unauthorized(s, &backend);
                return true;
            }
            Some(SessionTransferError::Forbidden(_)) => {
                Phase::Failed("filesPanel.error.accessDenied")
            }
            Some(SessionTransferError::MessagesPresent) => {
                Phase::Failed("commands.importSession.messagesPresent")
            }
            Some(SessionTransferError::InvalidRequest(_)) => {
                Phase::Failed("commands.importSession.invalid")
            }
            Some(SessionTransferError::TooLarge) => {
                Phase::Failed("commands.importSession.tooLarge")
            }
            Some(SessionTransferError::Unavailable) => {
                Phase::Failed("commands.importSession.unavailable")
            }
            _ => Phase::Failed("commands.importSession.failed"),
        },
    };
    if let Some(dialog) = s.command_palette.import.as_mut() {
        dialog.phase = next;
        // Both buttons were disabled while sending.
        let button = if dialog.openable().is_some() {
            CONFIRM
        } else {
            CANCEL
        };
        tx.focus_when_shown(button, true);
    }
    true
}
