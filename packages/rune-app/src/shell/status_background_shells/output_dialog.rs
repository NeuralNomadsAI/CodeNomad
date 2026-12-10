//! Background Shells output and actions.
//! Streams incremental output via `Backend::background_shell_output` at 1s cadence under
//! `platform::reads::cancellable`, with Copy, Refresh, and Stop & Remove controls.

use super::label::append_shell_output;
use crate::{State, backend::Backend, platform, screen, strings::t};
use codenomad_client::{
    Receiver, Sender,
    background_shells::{ShellInfo, ShellOutput},
    bounded,
};
use rune::{El, Tx};
use rune_theme_codenomad::{output_window, shell_output};
use std::time::Duration;

const POLL_INTERVAL_SECS: f64 = 1.0;
const MAX_ERROR_BACKOFF_SECS: f64 = 30.0;

type OutputReadFlight = (Sender<()>, Receiver<Result<ShellOutput, ()>>);
type ActionFn = Box<dyn Fn(&mut State, &mut Tx)>;

pub(crate) struct OutputDialogState {
    pub(crate) shell: ShellInfo,
    pub(crate) directory: String,
    pub(crate) return_focus: Option<String>,
    pub(crate) output: String,
    pub(crate) cursor: u64,
    pub(crate) truncated: bool,
    pub(crate) loading: bool,
    pub(crate) error: bool,
    position: output_window::Position,
    dirty: bool,
    /// The shell ended and its remaining output is still being read.
    draining: bool,
    consecutive_errors: u32,
    next_poll_at: Option<f64>,
    read: Option<OutputReadFlight>,
}

impl OutputDialogState {
    pub(crate) fn open(shell: ShellInfo, directory: String, return_focus: Option<String>) -> Self {
        Self {
            shell,
            directory,
            return_focus,
            output: String::new(),
            cursor: 0,
            truncated: false,
            loading: true,
            error: false,
            position: output_window::Position::default(),
            dirty: true,
            draining: false,
            consecutive_errors: 0,
            next_poll_at: None,
            read: None,
        }
    }

    fn is_running(&self) -> bool {
        self.shell.status == "running"
    }

    fn error_backoff_secs(&self) -> f64 {
        let shift = self.consecutive_errors.clamp(1, 5);
        (POLL_INTERVAL_SECS * (1u64 << shift) as f64).min(MAX_ERROR_BACKOFF_SECS)
    }

    pub(crate) fn update_shell(&mut self, fresh: ShellInfo) {
        let was_running = self.is_running();
        self.shell = fresh;
        if was_running && !self.is_running() {
            self.dirty = true;
            self.draining = true;
            self.next_poll_at = None;
        }
    }

    /// The shell left the running inventory: read its remaining output once, then stop polling.
    pub(crate) fn shell_ended(&mut self) {
        if self.is_running() {
            let mut ended = self.shell.clone();
            ended.status = "exited".to_owned();
            self.update_shell(ended);
        }
    }

    pub(crate) fn request_refresh(&mut self) {
        self.error = false;
        self.consecutive_errors = 0;
        self.dirty = true;
        self.next_poll_at = None;
    }

    pub(crate) fn cancel_read(&mut self) {
        self.read = None;
        self.loading = false;
        self.consecutive_errors = 0;
        self.dirty = self.is_running() || self.output.is_empty();
        self.next_poll_at = None;
    }

    pub(crate) fn poll(
        &mut self,
        now: f64,
        online: bool,
        backend: Option<&Backend>,
        reads: &platform::reads::Reads,
        wake: &rune::Waker,
        tx: &mut Tx,
    ) -> bool {
        let mut changed = false;

        if !online {
            if self.read.take().is_some() {
                changed = true;
            }
            if self.loading {
                self.loading = false;
                changed = true;
            }
            self.dirty = self.is_running() || self.output.is_empty();
            self.next_poll_at = None;
            return changed;
        }

        if let Some((_, rx)) = &self.read
            && let Ok(result) = rx.try_recv()
        {
            self.read = None;
            self.loading = false;
            match result {
                Ok(chunk) => {
                    self.error = false;
                    self.consecutive_errors = 0;
                    // A finished shell's tail can exceed one page: keep reading while it advances.
                    if !self.is_running()
                        && chunk.cursor > self.cursor
                        && chunk.cursor < chunk.byte_len()
                    {
                        self.dirty = true;
                    } else if !self.dirty {
                        // Done, unless the shell ended while this read was in flight.
                        self.draining = false;
                    }
                    self.cursor = chunk.cursor;
                    if !chunk.output.is_empty() {
                        let (next_out, local_trunc) =
                            append_shell_output(&self.output, &chunk.output);
                        self.output = next_out;
                        self.truncated = self.truncated || chunk.truncated || local_trunc;
                    } else if chunk.truncated {
                        self.truncated = true;
                    }
                    self.next_poll_at = self.is_running().then_some(now + POLL_INTERVAL_SECS);
                }
                Err(()) => {
                    self.error = true;
                    // An ended shell's remaining output is retried too, a bounded number of times.
                    if self.is_running() || (self.draining && self.consecutive_errors < 5) {
                        self.consecutive_errors = self.consecutive_errors.saturating_add(1);
                        self.next_poll_at = Some(now + self.error_backoff_secs());
                    } else {
                        self.draining = false;
                        self.next_poll_at = None;
                    }
                }
            }
            changed = true;
        }

        if !self.is_running() && !self.draining {
            self.next_poll_at = None;
        }

        if !self.dirty
            && self.read.is_none()
            && let Some(due) = self.next_poll_at
        {
            if now >= due {
                self.dirty = true;
                self.next_poll_at = None;
            } else {
                let wait = (due - now).clamp(0.05, MAX_ERROR_BACKOFF_SECS);
                tx.wake_after(Duration::from_secs_f64(wait));
            }
        }

        if self.dirty
            && self.read.is_none()
            && let Some(backend) = backend.cloned()
        {
            self.dirty = false;
            let (cancel_tx, cancel_rx) = bounded(1);
            let (out_tx, rx) = bounded(1);
            let gate = reads.clone();
            let wake = wake.clone();
            let directory = self.directory.clone();
            let shell_id = self.shell.id.clone();
            let cursor = self.cursor;
            platform::spawn(async move {
                // The open window is what the person watches: don't queue it behind scans.
                let Some(_permit) = gate.visible(&cancel_rx).await else {
                    return;
                };
                let Some(outcome) = platform::reads::cancellable(
                    &cancel_rx,
                    backend.background_shell_output(&directory, &shell_id, cursor, None),
                )
                .await
                else {
                    return;
                };
                if cancel_rx.try_recv().is_err() {
                    let _ = out_tx.send(outcome.map_err(|_| ())).await;
                    wake();
                }
            });
            self.read = Some((cancel_tx, rx));
            changed = true;
        }

        changed
    }
}

pub(crate) fn overlay(s: &State, layer: &mut Vec<El>) {
    let panel = &s.status_services.background_shells;
    let Some(dialog) = panel.output_dialog.as_ref() else {
        return;
    };

    let running = dialog.shell.status == "running";
    let stopping = panel.is_removing(&dialog.shell.id);
    let shell_id = dialog.shell.id.clone();

    let scope_copy = s.input_scope.clone();
    let scope_refresh = s.input_scope.clone();
    let scope_stop = s.input_scope.clone();
    let scope_close = s.input_scope.clone();

    let stop_handler: Option<ActionFn> = (running && !crate::chat::reader::placement_pending(s))
        .then(|| {
            let handler: ActionFn = Box::new(move |s: &mut State, _tx| {
                if s.current_scope(&scope_stop) && !crate::chat::reader::placement_pending(s) {
                    let wake = s.wake.clone();
                    s.status_services
                        .background_shells
                        .terminate_shell(shell_id.clone(), &wake);
                }
            });
            handler
        });

    shell_output::shell_output_dialog(
        t("backgroundProcessOutputDialog.title"),
        &dialog.shell.command,
        t("backgroundProcessOutputDialog.actions.close"),
        t("codeBlockInline.actions.copy"),
        t("instanceShell.rightPanel.actions.refresh"),
        running.then(|| t("instanceShell.backgroundProcesses.actions.stopRemove")),
        dialog
            .loading
            .then(|| t("backgroundProcessOutputDialog.loading")),
        dialog
            .truncated
            .then(|| t("backgroundProcessOutputDialog.truncatedNotice")),
        dialog
            .error
            .then(|| t("backgroundProcessOutputDialog.loadErrorFallback")),
        &dialog.output,
        dialog.loading,
        stopping,
        &dialog.position,
        dialog.return_focus.as_deref(),
        move |s: &mut State, tx| {
            if s.current_scope(&scope_copy)
                && let Some(dialog) = s.status_services.background_shells.output_dialog.as_ref()
                && !dialog.output.is_empty()
            {
                tx.copy(dialog.output.clone());
            }
        },
        move |s: &mut State, _tx| {
            if s.current_scope(&scope_refresh)
                && let Some(dialog) = s.status_services.background_shells.output_dialog.as_mut()
            {
                dialog.request_refresh();
            }
        },
        stop_handler,
        screen::action(&scope_close, |s| {
            s.status_services.background_shells.output_dialog = None;
        }),
        layer,
    );
}
