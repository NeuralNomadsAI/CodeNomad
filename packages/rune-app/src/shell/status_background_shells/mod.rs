//! Right-panel Status: Background Shells section, mirroring Solid `StatusTab.tsx`
//! (`renderBackgroundProcesses`) and `background-shell-row.tsx`.

mod label;
mod output_dialog;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

use crate::{State, backend::Backend, platform, screen, strings::t};
use codenomad_client::{
    Receiver, Sender,
    background_shells::{BackgroundShellsListOutcome, ShellInfo},
    bounded,
};
use rune::{El, Tx, col, text};
use rune_theme_codenomad::{
    Space, TextRole, git_panel,
    layout::{self, Layout},
    shell_output::{self, ShellRowState},
};

const BG_SHELLS_INFO_KEY: &str = "background-processes";
/// Re-list cadence while a shell runs, so its exit shows and releases the wake lock.
const RUNNING_REFRESH_SECS: f64 = 10.0;
/// Consecutive failed inventory reads after which the panel stops vouching for running shells.
const MAX_WATCH_FAILURES: u8 = 3;

type ReadFlight = (Sender<()>, Receiver<BackgroundShellsListOutcome>);

pub(crate) struct BackgroundShellsPanel {
    pub(crate) backend: Option<Backend>,
    pub(crate) directory: Option<String>,
    online: bool,
    visible: bool,
    pub(crate) expanded: bool,
    dirty: bool,
    loading: bool,
    pub(crate) failed: bool,
    pub(crate) unsupported: bool,
    was_running: bool,
    /// A conversation just went idle: list shells once even with the panel hidden.
    watch_idle: bool,
    next_refresh_at: Option<f64>,
    failures: u8,
    read: Option<ReadFlight>,
    removing: Vec<(String, Receiver<Result<(), ()>>)>,
    workspace_items: Vec<ShellInfo>,
    pub(crate) items: Vec<ShellInfo>,
    pub(crate) confirm_remove_id: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) output_dialog: Option<output_dialog::OutputDialogState>,
}

impl Default for BackgroundShellsPanel {
    fn default() -> Self {
        Self {
            backend: None,
            directory: None,
            online: false,
            visible: false,
            expanded: true,
            dirty: false,
            loading: false,
            failed: false,
            unsupported: false,
            was_running: false,
            watch_idle: false,
            next_refresh_at: None,
            failures: 0,
            read: None,
            removing: Vec::new(),
            workspace_items: Vec::new(),
            items: Vec::new(),
            confirm_remove_id: None,
            error: None,
            output_dialog: None,
        }
    }
}

impl BackgroundShellsPanel {
    fn filter_for_session(backend: Option<&Backend>, shells: &[ShellInfo]) -> Vec<ShellInfo> {
        let Some(session) = backend
            .map(|b| b.session.as_str())
            .filter(|id| !id.is_empty())
        else {
            return Vec::new();
        };
        shells
            .iter()
            .filter(|shell| shell.session_id() == Some(session))
            .cloned()
            .collect()
    }

    pub(crate) fn switch_session(&mut self, backend: &Backend) {
        if self
            .backend
            .as_ref()
            .is_some_and(|old| old.same_checkout(backend))
        {
            self.backend = Some(backend.clone());
            self.items = Self::filter_for_session(self.backend.as_ref(), &self.workspace_items);
            self.confirm_remove_id = None;
            self.output_dialog = None;
            self.dirty = true;
            // Another conversation of the folder may have started a shell meanwhile.
            self.start_watch();
        } else {
            self.bind(backend);
        }
    }

    pub(crate) fn attach(&mut self, backend: Option<&Backend>) {
        if backend.is_some_and(|next| self.same_scope(next)) {
            self.online(false);
            return;
        }
        let expanded = self.expanded;
        let visible = self.visible;
        *self = Self {
            expanded,
            visible,
            ..Self::default()
        };
    }

    pub(crate) fn bind(&mut self, backend: &Backend) {
        if backend.workspace.is_empty() {
            self.attach(None);
            return;
        }
        let online = self.online;
        let visible = self.visible;
        let expanded = self.expanded;
        if !self.same_scope(backend) {
            // A newly bound project checks once for shells already running.
            *self = Self {
                backend: Some(backend.clone()),
                directory: backend.session_directory.clone(),
                online,
                visible,
                expanded,
                dirty: true,
                watch_idle: true,
                ..Self::default()
            };
        } else if self.backend.is_none() {
            self.backend = Some(backend.clone());
            self.directory = backend.session_directory.clone();
            self.dirty = true;
            self.start_watch();
        }
    }

    pub(crate) fn same_scope(&self, next: &Backend) -> bool {
        self.backend.as_ref().is_some_and(|prev| {
            prev.same_session_scope(next) && prev.session_directory == next.session_directory
        })
    }

    pub(crate) fn online(&mut self, online: bool) {
        if self.online != online {
            self.online = online;
            self.dirty = true;
            // Reconnecting checks once for shells that kept running, panel shown or not.
            if online {
                self.start_watch();
            } else {
                self.watch_idle = false;
            }
            if !online {
                self.read = None;
                self.loading = false;
                if let Some(dialog) = &mut self.output_dialog {
                    dialog.cancel_read();
                }
            } else if let Some(dialog) = &mut self.output_dialog {
                dialog.request_refresh();
            }
        }
    }

    pub(crate) fn synchronized(&mut self) {
        if !self.online {
            self.online(true);
        }
    }

    pub(crate) fn location_moved(&mut self) {
        self.directory = None;
        self.read = None;
        self.loading = false;
        self.confirm_remove_id = None;
        self.output_dialog = None;
        self.workspace_items.clear();
        self.items.clear();
        self.next_refresh_at = None;
        if let Some(backend) = &mut self.backend {
            backend.session_directory = None;
        }
        self.invalidate();
        if self.backend.is_some() {
            self.start_watch();
        }
    }

    /// Whether a background shell of this workspace still runs: work that keeps the computer awake.
    pub(crate) fn has_running(&self) -> bool {
        // Offline rows, or rows no read could confirm lately, are only a display cache.
        self.online
            && self.failures < MAX_WATCH_FAILURES
            && self
                .workspace_items
                .iter()
                .any(|shell| shell.status == "running")
    }

    /// Whether an inventory read can run at all: a supported server and a selected conversation.
    fn can_watch(&self) -> bool {
        self.supported()
            && self
                .backend
                .as_ref()
                .is_some_and(|backend| !backend.session.trim().is_empty())
    }

    /// Starts a hidden check with a fresh failure budget.
    fn start_watch(&mut self) {
        self.watch_idle = true;
        self.failures = 0;
    }

    /// Wake-lock work: a running shell, or the pending check after a conversation went idle,
    /// so the lock passes from the conversation to its shell without a gap.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn keeps_awake(&self) -> bool {
        self.has_running() || (self.online && self.watch_idle && self.can_watch())
    }

    pub(crate) fn show(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            if visible {
                self.dirty = true;
            } else {
                // A running shell is still watched while hidden; retry the dropped read.
                self.dirty |= self.read.take().is_some();
                self.loading = false;
                self.confirm_remove_id = None;
            }
        }
    }

    pub(crate) fn toggle_section(&mut self) {
        self.expanded = !self.expanded;
        self.confirm_remove_id = None;
        // Collapsing keeps an inventory read in flight: the list is still watched.
        if self.expanded {
            self.dirty = true;
        }
    }

    pub(crate) fn invalidate(&mut self) {
        if self.backend.is_some() {
            self.unsupported = false;
            self.dirty = true;
        }
    }

    pub(crate) fn confirm_open(&self) -> bool {
        self.confirm_remove_id.is_some()
    }

    pub(crate) fn cancel_remove_confirm(&mut self, tx: &mut Tx) -> bool {
        if let Some(id) = self.confirm_remove_id.take() {
            tx.return_focus(format!("background-shell-remove-{id}"), tx.focus_visible());
            return true;
        }
        false
    }

    pub(crate) fn dismiss_confirm(&mut self, tx: &mut Tx) -> bool {
        self.cancel_remove_confirm(tx)
    }

    pub(crate) fn is_removing(&self, id: &str) -> bool {
        self.removing.iter().any(|(item_id, _)| item_id == id)
    }

    pub(crate) fn open_output(&mut self, shell_id: &str) {
        let Some(shell) = self.items.iter().find(|item| item.id == shell_id).cloned() else {
            return;
        };
        let Some(directory) = self
            .directory
            .clone()
            .or_else(|| {
                self.backend
                    .as_ref()
                    .and_then(|b| b.session_directory.clone())
            })
            .or_else(|| (!shell.cwd.is_empty()).then(|| shell.cwd.clone()))
        else {
            return;
        };
        self.output_dialog = Some(output_dialog::OutputDialogState::open(
            shell,
            directory,
            Some(format!("background-shell-open-{shell_id}")),
        ));
    }

    pub(crate) fn terminate_shell(&mut self, id: String, wake: &rune::Waker) {
        if !self.online || self.is_removing(&id) {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let shell_cwd = self
            .items
            .iter()
            .find(|item| item.id == id)
            .map(|item| item.cwd.clone())
            .filter(|cwd| !cwd.is_empty());
        let Some(directory) = self
            .directory
            .clone()
            .or_else(|| backend.session_directory.clone())
            .or(shell_cwd)
        else {
            return;
        };
        self.error = None;
        let (tx, rx) = bounded(1);
        let wake = wake.clone();
        let shell_id = id.clone();
        platform::spawn(async move {
            let outcome = backend
                .terminate_background_shell(&directory, &shell_id)
                .await
                .map_err(|_| ());
            let _ = tx.send(outcome).await;
            wake();
        });
        self.removing.push((id, rx));
    }

    pub(crate) fn supported(&self) -> bool {
        let Some(backend) = &self.backend else {
            return false;
        };
        if self.unsupported {
            return false;
        }
        backend.client.server_identity().is_none() || backend.client.supports("background-shells")
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn poll(
        &mut self,
        now: f64,
        running: bool,
        fallback_directory: Option<&str>,
        reads: &platform::reads::Reads,
        wake: &rune::Waker,
        tx: &mut Tx,
    ) -> bool {
        let mut changed = false;

        if self.was_running && !running && self.backend.is_some() {
            self.dirty = true;
            self.start_watch();
        }
        // No read can run (no conversation, unsupported server): nothing to wait for.
        if self.watch_idle && !self.can_watch() {
            self.watch_idle = false;
        }
        self.was_running = running;

        if let Some((_, rx)) = &self.read
            && let Ok(outcome) = rx.try_recv()
        {
            self.read = None;
            self.loading = false;
            match outcome {
                BackgroundShellsListOutcome::Ok { directory, shells } => {
                    self.directory = Some(directory);
                    self.workspace_items = shells;
                    self.failures = 0;
                    // An idle check queued after this read started still needs its own read.
                    if !self.dirty {
                        self.watch_idle = false;
                    }
                    self.next_refresh_at = self.has_running().then_some(now + RUNNING_REFRESH_SECS);
                    self.items =
                        Self::filter_for_session(self.backend.as_ref(), &self.workspace_items);
                    self.failed = false;
                    self.unsupported = false;
                    if let Some(confirm) = &self.confirm_remove_id
                        && !self.items.iter().any(|item| &item.id == confirm)
                    {
                        self.confirm_remove_id = None;
                    }
                    if let Some(dialog) = &mut self.output_dialog {
                        match self
                            .workspace_items
                            .iter()
                            .find(|item| item.id == dialog.shell.id)
                        {
                            Some(fresh) => dialog.update_shell(fresh.clone()),
                            // The inventory lists running shells only: a missing one ended.
                            None => dialog.shell_ended(),
                        }
                    }
                }
                BackgroundShellsListOutcome::Unsupported => {
                    self.unsupported = true;
                    self.failed = false;
                    self.watch_idle = false;
                    self.next_refresh_at = None;
                    self.workspace_items.clear();
                    self.items.clear();
                    self.confirm_remove_id = None;
                }
                BackgroundShellsListOutcome::Failed => {
                    self.failed = true;
                    // Keep checking a shell known to run, or the pending idle check, a few
                    // times; past that neither holds the wake lock.
                    self.failures = self.failures.saturating_add(1);
                    if self.failures >= MAX_WATCH_FAILURES {
                        self.watch_idle = false;
                    } else if self.has_running() || self.watch_idle {
                        self.next_refresh_at = Some(now + RUNNING_REFRESH_SECS);
                    }
                }
            }
            changed = true;
        }

        let mut i = 0;
        while i < self.removing.len() {
            if let Ok(outcome) = self.removing[i].1.try_recv() {
                let (id, _) = self.removing.remove(i);
                match outcome {
                    Ok(()) => {
                        let next_focus =
                            self.items.iter().position(|item| item.id == id).map(|idx| {
                                self.items
                                    .get(idx + 1)
                                    .or_else(|| idx.checked_sub(1).and_then(|p| self.items.get(p)))
                                    .map(|neighbor| {
                                        format!("background-shell-remove-{}", neighbor.id)
                                    })
                                    .unwrap_or_else(|| "status-background-processes".to_owned())
                            });
                        self.workspace_items.retain(|item| item.id != id);
                        self.items.retain(|item| item.id != id);
                        let was_confirming = self.confirm_remove_id.as_deref() == Some(id.as_str());
                        if was_confirming {
                            self.confirm_remove_id = None;
                        }
                        if self
                            .output_dialog
                            .as_ref()
                            .is_some_and(|dialog| dialog.shell.id == id)
                        {
                            self.output_dialog = None;
                        }
                        if was_confirming && let Some(target) = next_focus {
                            tx.return_focus(target, tx.focus_visible());
                        }
                        self.dirty = true;
                    }
                    Err(()) => {
                        self.error = Some(t("instanceShell.backgroundProcesses.error").to_owned());
                    }
                }
                changed = true;
            } else {
                i += 1;
            }
        }

        if !self.dirty
            && self.read.is_none()
            && let Some(due) = self.next_refresh_at
        {
            if !self.has_running() && !self.watch_idle {
                self.next_refresh_at = None;
            } else if now >= due {
                self.next_refresh_at = None;
                self.dirty = true;
            } else {
                tx.wake_after(std::time::Duration::from_secs_f64(
                    (due - now).clamp(0.05, RUNNING_REFRESH_SECS),
                ));
            }
        }

        if (self.visible || self.watch_idle || self.has_running())
            && self.online
            && self.dirty
            && self.supported()
            && self.read.is_none()
            && let Some(backend) = self.backend.clone()
            && !backend.session.trim().is_empty()
        {
            self.dirty = false;
            self.loading = true;
            let (cancel_tx, cancel_rx) = bounded(1);
            let (out_tx, rx) = bounded(1);
            let gate = reads.clone();
            let wake = wake.clone();
            let fallback = fallback_directory
                .map(str::to_owned)
                .or_else(|| self.directory.clone());
            platform::spawn(async move {
                let Some(_permit) = gate.background(&cancel_rx).await else {
                    return;
                };
                let Some(outcome) = platform::reads::cancellable(
                    &cancel_rx,
                    backend.load_background_shells(fallback.as_deref()),
                )
                .await
                else {
                    return;
                };
                if cancel_rx.try_recv().is_err() {
                    let _ = out_tx.send(outcome).await;
                    wake();
                }
            });
            self.read = Some((cancel_tx, rx));
            changed = true;
        }

        let online = self.online;
        let backend_ref = self.backend.as_ref();
        if let Some(dialog) = &mut self.output_dialog {
            changed |= dialog.poll(now, online, backend_ref, reads, wake, tx);
        }

        changed
    }
}

pub(crate) fn output_dialog_overlay(s: &State, layer: &mut Vec<El>) {
    output_dialog::overlay(s, layer);
}

fn row_state(shell: &ShellInfo) -> ShellRowState {
    match shell.status.as_str() {
        "running" => ShellRowState::Running,
        "killed" => ShellRowState::Killed,
        "timeout" => ShellRowState::Timeout,
        _ => {
            if shell.exit_code.is_some_and(|code| code != 0) {
                ShellRowState::Failed
            } else {
                ShellRowState::Exited
            }
        }
    }
}

fn status_key(state: ShellRowState) -> &'static str {
    match state {
        ShellRowState::Running => "instanceShell.backgroundProcesses.status.running",
        ShellRowState::Exited => "instanceShell.backgroundProcesses.status.exited",
        ShellRowState::Timeout => "instanceShell.backgroundProcesses.status.timeout",
        ShellRowState::Killed => "instanceShell.backgroundProcesses.status.killed",
        ShellRowState::Failed => "instanceShell.backgroundProcesses.status.failed",
    }
}

fn confirm_remove_card(s: &State, shell: &ShellInfo, busy: bool) -> El {
    let running = shell.status == "running";
    let title = t(if running {
        "instanceShell.backgroundProcesses.stopRemove.title"
    } else {
        "instanceShell.backgroundProcesses.remove.title"
    });
    let message = t(if running {
        "instanceShell.backgroundProcesses.stopRemove.message"
    } else {
        "instanceShell.backgroundProcesses.remove.message"
    })
    .replace("{title}", &shell.command);
    let confirm_label = t(if running {
        "instanceShell.backgroundProcesses.actions.stopRemove"
    } else {
        "instanceShell.backgroundProcesses.actions.remove"
    });
    let id = shell.id.clone();
    let scope_confirm = s.input_scope.clone();
    let scope_cancel = s.input_scope.clone();
    let escape_scope = s.input_scope.clone();
    let modal_scope = s.input_scope.clone();
    col()
        .key("background-shell-confirm-remove")
        .full_width()
        .inset_surface()
        .pad(Space::Sm)
        .separate(Space::Xs)
        .role("alertdialog")
        .label(title)
        .description(&message)
        .modal_tx(true, move |s: &mut State, tx| {
            if s.current_scope(&modal_scope) {
                s.status_services
                    .background_shells
                    .cancel_remove_confirm(tx);
            }
        })
        .child(
            text(title)
                .text_role(TextRole::Button)
                .role("heading")
                .wrap(),
        )
        .child(text(&message).text_role(TextRole::Small).wrap())
        .child(
            layout::action_row()
                .child(
                    layout::button_tx(
                        t("alertDialog.actions.cancel"),
                        busy,
                        screen::action_tx(&scope_cancel, |s, tx| {
                            s.status_services
                                .background_shells
                                .cancel_remove_confirm(tx);
                        }),
                    )
                    .key("background-shell-confirm-cancel")
                    .autofocus(),
                )
                .child(
                    layout::button(
                        confirm_label,
                        busy,
                        screen::action(&scope_confirm, move |s| {
                            let wake = s.wake.clone();
                            s.status_services
                                .background_shells
                                .terminate_shell(id.clone(), &wake);
                        }),
                    )
                    .key("background-shell-confirm-ok"),
                ),
        )
        .on_key(move |s: &mut State, key, tx| {
            if s.current_scope(&escape_scope)
                && !tx.key_repeat()
                && key.mods == rune::Mods::default()
                && key.key == rune::Key::Escape
            {
                s.status_services
                    .background_shells
                    .cancel_remove_confirm(tx)
            } else {
                false
            }
        })
}

pub(super) fn view(s: &State) -> Option<El> {
    if crate::chat::reader::placement_pending(s) {
        return None;
    }
    let panel = &s.status_services.background_shells;
    if !panel.supported() {
        return None;
    }
    if panel.items.is_empty() && panel.error.is_none() && !panel.failed {
        return None;
    }

    let title = t("instanceShell.rightPanel.sections.backgroundProcesses");
    let info = super::right_panel::section_info_tip(
        s,
        "status-background-processes-info",
        BG_SHELLS_INFO_KEY,
        title,
        t("instanceShell.rightPanel.sections.backgroundProcesses.tooltip"),
    );

    let collapsed_summary = if panel.expanded || panel.items.is_empty() {
        None
    } else {
        let running = panel
            .items
            .iter()
            .filter(|shell| row_state(shell) == ShellRowState::Running)
            .count();
        let total = panel.items.len();
        Some(if running > 0 && running == total {
            format!(
                "{running} {}",
                t("instanceShell.backgroundProcesses.status.running")
            )
        } else if running > 0 {
            format!(
                "{running}/{total} {}",
                t("instanceShell.backgroundProcesses.status.running")
            )
        } else {
            total.to_string()
        })
    };

    let body = if panel.expanded {
        let mut content = col().full_width().separate(Space::Xs);

        if let Some(err) = &panel.error {
            content = content.child(
                rune_theme_codenomad::feedback::inline_error(err)
                    .key("background-shells-action-error"),
            );
        }

        if let Some(confirm_id) = &panel.confirm_remove_id
            && let Some(shell) = panel.items.iter().find(|item| &item.id == confirm_id)
        {
            content = content.child(confirm_remove_card(s, shell, panel.is_removing(confirm_id)));
        }

        if panel.failed {
            content = content.child(
                git_panel::note(t("instanceShell.backgroundProcesses.error"), "alert")
                    .key("background-shells-error"),
            );
        }

        if !panel.items.is_empty() {
            let mut list = col()
                .key("background-shells-list")
                .full_width()
                .separate(Space::Xs);
            for shell in &panel.items {
                let state = row_state(shell);
                let status_label = t(status_key(state));
                let parsed = label::shell_command_label(&shell.command);
                let remove_label = t(if state == ShellRowState::Running {
                    "instanceShell.backgroundProcesses.actions.stopRemove"
                } else {
                    "instanceShell.backgroundProcesses.actions.remove"
                });
                let removing = panel.loading || panel.is_removing(&shell.id);
                let open_id = shell.id.clone();
                let remove_id = shell.id.clone();
                let scope_open = s.input_scope.clone();
                let scope_remove = s.input_scope.clone();
                list = list.child(shell_output::background_shell_row(
                    &shell.id,
                    parsed.as_ref().map(|p| p.program.as_str()),
                    parsed.as_ref().map(|p| p.args.as_str()),
                    &shell.command,
                    status_label,
                    state,
                    remove_label,
                    removing,
                    move |s: &mut State, _tx| {
                        if s.current_scope(&scope_open) {
                            s.status_services.background_shells.open_output(&open_id);
                        }
                    },
                    move |s: &mut State, _tx| {
                        if s.current_scope(&scope_remove) {
                            s.status_services.background_shells.confirm_remove_id =
                                Some(remove_id.clone());
                        }
                    },
                ));
            }
            content = content.child(list);
        }
        Some(content)
    } else {
        None
    };

    Some(super::right_panel::status_section_with_header(
        s,
        "status-background-processes",
        title,
        panel.expanded,
        None,
        collapsed_summary.as_deref(),
        Some(info),
        body,
        screen::action(&s.input_scope, |s| {
            s.status_services.background_shells.toggle_section();
            super::right_panel::close_info_tip(s, BG_SHELLS_INFO_KEY);
        }),
    ))
}
