//! Right-panel Status: Background Shells section (`ST2`), mirroring Solid `StatusTab.tsx`
//! (`renderBackgroundProcesses`) and `background-shell-row.tsx`.

mod label;
mod output_dialog;

use crate::{
    State,
    backend::Backend,
    platform, screen,
    strings::{locale, t},
};
use codenomad_client::{
    Receiver, Sender,
    background_shells::{BackgroundShellsListOutcome, ShellInfo},
    bounded,
};
use rune::{El, Tx, col, text};
use rune_theme_codenomad::{
    Space, TextRole, git_panel,
    layout::{self, Layout},
    settings,
    shell_output::{self, ShellRowState},
};

const BG_SHELLS_INFO_KEY: &str = "background-processes";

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
    read: Option<ReadFlight>,
    removing: Vec<(String, Receiver<Result<(), ()>>)>,
    pub(crate) items: Vec<ShellInfo>,
    pub(crate) confirm_remove_id: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) output_dialog: Option<output_dialog::OutputDialogState>,
    pub(crate) viewport: [f32; 2],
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
            read: None,
            removing: Vec::new(),
            items: Vec::new(),
            confirm_remove_id: None,
            error: None,
            output_dialog: None,
            viewport: [0.0, 0.0],
        }
    }
}

impl BackgroundShellsPanel {
    pub(crate) fn attach(&mut self, backend: Option<&Backend>) {
        if backend.is_some_and(|next| self.same_scope(next)) {
            self.online(false);
            return;
        }
        let expanded = self.expanded;
        let visible = self.visible;
        let viewport = self.viewport;
        *self = Self {
            expanded,
            visible,
            viewport,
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
        let viewport = self.viewport;
        if !self.same_scope(backend) {
            *self = Self {
                backend: Some(backend.clone()),
                directory: backend.session_directory.clone(),
                online,
                visible,
                expanded,
                dirty: true,
                viewport,
                ..Self::default()
            };
        } else if self.backend.is_none() {
            self.backend = Some(backend.clone());
            self.directory = backend.session_directory.clone();
            self.dirty = true;
        }
    }

    pub(crate) fn same_scope(&self, next: &Backend) -> bool {
        self.backend.as_ref().is_some_and(|prev| {
            prev.base == next.base
                && prev.workspace == next.workspace
                && prev.session == next.session
                && prev.client.same_connection(&next.client)
                && prev.session_directory == next.session_directory
        })
    }

    pub(crate) fn online(&mut self, online: bool) {
        if self.online != online {
            self.online = online;
            self.dirty = true;
            if !online {
                self.read = None;
                if let Some(dialog) = &mut self.output_dialog {
                    dialog.cancel_read();
                }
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
        self.confirm_remove_id = None;
        self.output_dialog = None;
        if let Some(backend) = &mut self.backend {
            backend.session_directory = None;
        }
        self.invalidate();
    }

    pub(crate) fn show(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            if visible {
                self.dirty = true;
            } else {
                self.read = None;
                self.confirm_remove_id = None;
            }
        }
    }

    pub(crate) fn toggle_section(&mut self) {
        self.expanded = !self.expanded;
        self.confirm_remove_id = None;
        if self.expanded {
            self.dirty = true;
        } else {
            self.read = None;
        }
    }

    pub(crate) fn invalidate(&mut self) {
        if self.backend.is_some() {
            self.unsupported = false;
            self.dirty = true;
        }
    }

    pub(crate) fn request_refresh(&mut self) {
        if !self.online || self.read.is_some() {
            return;
        }
        self.failed = false;
        self.error = None;
        self.unsupported = false;
        self.dirty = true;
    }

    pub(crate) fn confirm_open(&self) -> bool {
        self.output_dialog.is_some() || self.confirm_remove_id.is_some()
    }

    pub(crate) fn dismiss_confirm(&mut self, tx: &mut Tx) -> bool {
        if let Some(dialog) = self.output_dialog.take() {
            if let Some(target) = dialog.return_focus {
                tx.return_focus(target, false);
            }
            return true;
        }
        if let Some(id) = self.confirm_remove_id.take() {
            tx.return_focus(format!("background-shell-remove-{id}"), false);
            return true;
        }
        false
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
                    self.items = shells;
                    self.failed = false;
                    self.unsupported = false;
                    if let Some(confirm) = &self.confirm_remove_id
                        && !self.items.iter().any(|item| &item.id == confirm)
                    {
                        self.confirm_remove_id = None;
                    }
                    if let Some(dialog) = &mut self.output_dialog
                        && let Some(fresh) = self
                            .items
                            .iter()
                            .find(|item| item.id == dialog.shell.id)
                            .cloned()
                    {
                        dialog.shell = fresh;
                    }
                }
                BackgroundShellsListOutcome::Unsupported => {
                    self.unsupported = true;
                    self.failed = false;
                    self.items.clear();
                    self.confirm_remove_id = None;
                }
                BackgroundShellsListOutcome::Failed => {
                    self.failed = true;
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
                        self.items.retain(|item| item.id != id);
                        if self.confirm_remove_id.as_deref() == Some(id.as_str()) {
                            self.confirm_remove_id = None;
                        }
                        if self
                            .output_dialog
                            .as_ref()
                            .is_some_and(|dialog| dialog.shell.id == id)
                        {
                            self.output_dialog = None;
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

        if self.visible
            && self.expanded
            && self.online
            && self.dirty
            && self.supported()
            && self.read.is_none()
            && let Some(backend) = self.backend.clone()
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

pub(crate) fn measure(s: &mut State, [_, _, w, h]: [f32; 4]) -> bool {
    let next = [w, h];
    let panel = &mut s.status_services.background_shells;
    if panel.viewport != next {
        panel.viewport = next;
        return panel.output_dialog.is_some();
    }
    false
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

fn format_tooltip(shell: &ShellInfo, status_label: &str, loc: &str) -> String {
    let mut lines = vec![shell.command.clone(), status_label.to_owned()];
    if !shell.cwd.is_empty() {
        lines.push(format!(
            "{} {}",
            t("instanceShell.backgroundProcesses.details.cwd"),
            shell.cwd
        ));
    }
    if !shell.shell.is_empty() {
        lines.push(format!(
            "{} {}",
            t("instanceShell.backgroundProcesses.details.shell"),
            shell.shell
        ));
    }
    if let Some(pid) = shell.pid {
        lines.push(t("instanceShell.backgroundProcesses.pid").replace("{pid}", &pid.to_string()));
    }
    if let Some(code) = shell.exit_code {
        lines.push(
            t("instanceShell.backgroundProcesses.exitCode").replace("{code}", &code.to_string()),
        );
    }
    if let Some(started) = shell.started_at
        && let Some(date) = super::status_usage::date::short_local(started as f64, loc)
    {
        lines.push(t("instanceShell.backgroundProcesses.details.started").replace("{date}", &date));
    }
    if let Some(ended) = shell.completed_at
        && let Some(date) = super::status_usage::date::short_local(ended as f64, loc)
    {
        lines.push(t("instanceShell.backgroundProcesses.details.ended").replace("{date}", &date));
    }
    lines.join("\n")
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
    col()
        .key("background-shell-confirm-remove")
        .full_width()
        .inset_surface()
        .pad(Space::Sm)
        .separate(Space::Xs)
        .role("region")
        .label(title)
        .child(text(title).text_role(TextRole::Button).wrap())
        .child(text(message).text_role(TextRole::Small).wrap())
        .child(
            layout::action_row()
                .child(
                    layout::button(
                        t("alertDialog.actions.cancel"),
                        busy,
                        screen::action(&scope_cancel, |s| {
                            s.status_services.background_shells.confirm_remove_id = None;
                        }),
                    )
                    .key("background-shell-confirm-cancel"),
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
}

pub(super) fn view(s: &State) -> Option<El> {
    let panel = &s.status_services.background_shells;
    if !panel.supported() {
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

    let body = if panel.expanded {
        let mut content = col().full_width().separate(Space::Xs);
        let scope_refresh = s.input_scope.clone();
        content = content.child(shell_output::background_shells_toolbar(
            t("instanceShell.rightPanel.actions.refresh"),
            panel.loading || !panel.online,
            move |s: &mut State, _tx| {
                if s.current_scope(&scope_refresh) {
                    s.status_services.background_shells.request_refresh();
                }
            },
        ));

        if let Some(err) = &panel.error {
            content = content
                .child(settings::palette::save_error(err).key("background-shells-action-error"));
        }

        if let Some(confirm_id) = &panel.confirm_remove_id
            && let Some(shell) = panel.items.iter().find(|item| &item.id == confirm_id)
        {
            content = content.child(confirm_remove_card(s, shell, panel.is_removing(confirm_id)));
        }

        if panel.failed && panel.items.is_empty() {
            content = content.child(
                git_panel::note(t("instanceShell.backgroundProcesses.error"), "alert")
                    .key("background-shells-error"),
            );
        } else if panel.loading && panel.items.is_empty() {
            content = content.child(
                git_panel::note(t("instanceShell.backgroundProcesses.loading"), "status")
                    .key("background-shells-loading"),
            );
        } else if panel.items.is_empty() {
            content = content.child(
                git_panel::note(t("instanceShell.backgroundProcesses.empty"), "status")
                    .key("background-shells-empty"),
            );
        } else {
            let loc = locale();
            let mut list = col()
                .key("background-shells-list")
                .full_width()
                .separate(Space::Xs);
            for shell in &panel.items {
                let state = row_state(shell);
                let status_label = t(status_key(state));
                let tooltip = format_tooltip(shell, status_label, loc);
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
                    &tooltip,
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

    Some(super::right_panel::status_section(
        s,
        "status-background-processes",
        title,
        panel.expanded,
        Some(info),
        body,
        screen::action(&s.input_scope, |s| {
            s.status_services.background_shells.toggle_section();
            super::right_panel::close_info_tip(s, BG_SHELLS_INFO_KEY);
        }),
    ))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::files::test_http::Http;
    use rune::{Env, Runtime};
    use serde_json::json;

    fn sample_shell(id: &str, command: &str, status: &str) -> ShellInfo {
        ShellInfo {
            id: id.into(),
            command: command.into(),
            cwd: "/repo".into(),
            shell: "/bin/bash".into(),
            file: "/tmp/sh.log".into(),
            status: status.into(),
            pid: Some(4242),
            exit_code: (status != "running").then_some(0),
            signal: None,
            metadata: Default::default(),
            started_at: Some(1_700_000_000_000),
            completed_at: None,
        }
    }

    #[test]
    fn bind_preserves_online_visible_expanded_across_session_switches() {
        platform::block_on(async {
            let http = Http::new().await;
            let mut panel = BackgroundShellsPanel::default();
            panel.online(true);
            panel.show(true);
            panel.expanded = true;

            let mut b1 = http.backend.clone();
            b1.session = "ses_one".into();
            b1.session_directory = Some("/repo".into());
            panel.bind(&b1);
            assert!(panel.online);
            assert!(panel.visible);
            assert!(panel.expanded);
            assert!(panel.dirty);

            panel.dirty = false;
            let mut b2 = http.backend.clone();
            b2.session = "ses_two".into();
            b2.session_directory = Some("/repo/wt".into());
            panel.bind(&b2);
            assert!(panel.online);
            assert!(panel.visible);
            assert!(panel.dirty);
            assert_eq!(panel.directory.as_deref(), Some("/repo/wt"));
        });
    }

    #[test]
    fn loads_inventory_opens_output_dialog_copies_output_and_terminates_shell() {
        platform::block_on(async {
            let http = Http::new().await;
            let mut backend = http.backend.clone();
            backend.session = "ses_bg".into();
            backend.session_directory = Some("/repo".into());

            let mut s = crate::init();
            s.show_chat();
            s.status_services.bind(&backend);
            s.status_services.online(true);
            s.status_services.show(true);

            // 1. Poll inventory
            let mut tx = Tx::default();
            assert!(
                s.status_services
                    .background_shells
                    .poll(0.0, false, None, &s.reads, &s.wake, &mut tx,)
            );
            let req = http.accept().await;
            assert!(
                req.header
                    .starts_with("GET /api/workspaces/owned/background-shells?directory=%2Frepo"),
                "{}",
                req.header
            );
            req.reply(
                200,
                json!({
                    "location": { "directory": "/repo" },
                    "data": [{
                        "id": "sh_live",
                        "command": "npm run dev -- --port 3000",
                        "cwd": "/repo",
                        "shell": "/bin/bash",
                        "file": "/tmp/sh_live.log",
                        "status": "running",
                        "pid": 1234,
                        "time": { "started": 1700000000000u64 }
                    }]
                }),
            )
            .await;

            // Drain response
            for _ in 0..50 {
                if s.status_services
                    .background_shells
                    .poll(0.1, false, None, &s.reads, &s.wake, &mut tx)
                    && !s.status_services.background_shells.items.is_empty()
                {
                    break;
                }
                platform::sleep(std::time::Duration::from_millis(5)).await;
            }
            assert_eq!(s.status_services.background_shells.items.len(), 1);
            assert_eq!(s.status_services.background_shells.items[0].id, "sh_live");

            // 2. Open output dialog & poll output
            s.status_services.background_shells.open_output("sh_live");
            assert!(s.status_services.confirm_open());
            s.status_services
                .background_shells
                .poll(0.2, false, None, &s.reads, &s.wake, &mut tx);
            let out_req = http.accept().await;
            assert!(
                out_req
                    .header
                    .starts_with("GET /workspaces/owned/instance/api/shell/sh_live/output?"),
                "{}",
                out_req.header
            );
            out_req
                .reply(
                    200,
                    json!({
                        "data": {
                            "output": "\u{001b}[32mServer listening\u{001b}[0m\n",
                            "cursor": 27,
                            "size": 27,
                            "truncated": false
                        }
                    }),
                )
                .await;
            for _ in 0..50 {
                if s.status_services
                    .background_shells
                    .poll(0.3, false, None, &s.reads, &s.wake, &mut tx)
                    && s.status_services
                        .background_shells
                        .output_dialog
                        .as_ref()
                        .is_some_and(|d| !d.loading)
                {
                    break;
                }
                platform::sleep(std::time::Duration::from_millis(5)).await;
            }
            let dialog = s
                .status_services
                .background_shells
                .output_dialog
                .as_ref()
                .expect("output dialog");
            assert!(dialog.output.contains("Server listening"));
            assert_eq!(dialog.cursor, 27);

            // 3. Render section + overlay dialog & test Copy + Stop & Remove
            let render = |s: &State, cx: &mut rune::Cx<State>| {
                layout::render(cx, |_| {
                    crate::strings::with_locale("fr", || {
                        let mut layer = Vec::new();
                        output_dialog_overlay(s, &mut layer);
                        layout::with_overlays(
                            col().full_width().full_height().children(view(s)),
                            layer,
                        )
                    })
                })
            };
            let clipboard = rune::clipboard::memory();
            let mut rt = Runtime::new(s, render, (1280.0, 800.0), Env::new(true, 1.0));
            rt.use_clipboard(&clipboard);
            rt.frame(0.0);
            let a11y = rt.accessibility_json().to_string();
            assert!(a11y.contains("Sortie en arrière-plan"), "{a11y}");
            assert!(a11y.contains("Server listening"), "{a11y}");

            // Press Copy
            let copy = rt
                .elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some("shell-output-copy"))
                .expect("copy button");
            let [cx, cy, cw, ch] = copy.target;
            rt.pointer_down(cx + cw * 0.5, cy + ch * 0.5);
            rt.pointer_up(cx + cw * 0.5, cy + ch * 0.5);
            rt.frame(1.1);
            assert!(
                clipboard
                    .text()
                    .map(|text| text.to_string())
                    .unwrap_or_default()
                    .contains("Server listening")
            );

            // Press Stop & Remove from dialog -> sends DELETE
            let stop = rt
                .elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some("shell-output-stop"))
                .expect("stop button");
            let [sx, sy, sw, sh] = stop.target;
            rt.pointer_down(sx + sw * 0.5, sy + sh * 0.5);
            rt.pointer_up(sx + sw * 0.5, sy + sh * 0.5);
            rt.frame(1.2);
            let del_req = http.accept().await;
            assert!(
                del_req
                    .header
                    .starts_with("DELETE /workspaces/owned/instance/api/shell/sh_live?"),
                "{}",
                del_req.header
            );
            del_req.reply(204, json!({})).await;

            for _ in 0..50 {
                let mut tx2 = Tx::default();
                rt.state.status_services.background_shells.poll(
                    1.5,
                    false,
                    None,
                    &rt.state.reads,
                    &rt.state.wake,
                    &mut tx2,
                );
                if rt.state.status_services.background_shells.items.is_empty()
                    && rt
                        .state
                        .status_services
                        .background_shells
                        .output_dialog
                        .is_none()
                {
                    break;
                }
                platform::sleep(std::time::Duration::from_millis(5)).await;
            }
            assert!(rt.state.status_services.background_shells.items.is_empty());
            assert!(
                rt.state
                    .status_services
                    .background_shells
                    .output_dialog
                    .is_none()
            );
        });
    }

    #[test]
    fn dismiss_confirm_closes_output_dialog_and_returns_focus() {
        let mut panel = BackgroundShellsPanel::default();
        panel.directory = Some("/repo".into());
        panel.items = vec![sample_shell("sh_9", "python app.py", "running")];
        panel.open_output("sh_9");
        assert!(panel.confirm_open());

        let mut tx = Tx::default();
        assert!(panel.dismiss_confirm(&mut tx));
        assert!(!panel.confirm_open());
    }
}
