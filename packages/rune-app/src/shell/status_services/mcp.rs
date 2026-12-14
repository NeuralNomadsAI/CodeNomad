//! Right-panel Status: MCP Servers section state, actions, and view.
use super::{
    barrier::{self, Kind},
    mcp_oauth::McpOAuth,
};
use crate::{State, backend::Backend, platform, screen, strings::t};
use codenomad_client::{
    Receiver, Sender, bounded,
    plugins::{
        ActionError,
        mcp::{self, McpSnapshot, McpState},
    },
};
use rune::{El, Tx, col};
use rune_theme_codenomad::{
    Space,
    layout::{self, Layout},
    shell,
    status_dot::{DotTone, StatusDot},
};
use std::collections::{HashMap, HashSet};

enum ReadOutcome {
    Snapshot(McpSnapshot, HashMap<String, u64>),
    Unsupported,
    Failed,
}

type ReadFlight = (Sender<()>, Receiver<ReadOutcome>, HashMap<String, u64>);

const MCP_INFO_KEY: &str = "mcp";

pub(super) struct McpPanel {
    observer: u64,
    pub(super) expanded: bool,
    pub(super) backend: Option<Backend>,
    online: bool,
    visible: bool,
    dirty: bool,
    location_unconfirmed: bool,
    confirmed_generations: HashMap<String, u64>,
    attempted_generations: HashMap<String, u64>,
    unconfirmed_servers: HashSet<String>,
    read: Option<ReadFlight>,
    pending_toggles: Vec<(String, String, u64)>,
    pub(super) snapshot: Option<McpSnapshot>,
    pub(super) unsupported: bool,
    pub(super) write_unsupported: bool,
    pub(super) failed: bool,
    action_error: Option<String>,
    pub(super) oauth: McpOAuth,
}

impl Default for McpPanel {
    fn default() -> Self {
        Self {
            observer: barrier::next_observer(),
            expanded: true,
            backend: None,
            online: false,
            visible: false,
            dirty: false,
            location_unconfirmed: false,
            confirmed_generations: HashMap::new(),
            attempted_generations: HashMap::new(),
            unconfirmed_servers: HashSet::new(),
            read: None,
            pending_toggles: Vec::new(),
            snapshot: None,
            unsupported: false,
            write_unsupported: false,
            failed: false,
            action_error: None,
            oauth: McpOAuth::default(),
        }
    }
}

impl McpPanel {
    pub(super) fn switch_session(&mut self, backend: &Backend) {
        if self
            .backend
            .as_ref()
            .is_some_and(|old| old.same_checkout(backend))
        {
            self.backend = Some(backend.clone());
        } else {
            self.bind(backend);
        }
    }

    pub(super) fn attach(&mut self, backend: Option<&Backend>) {
        if backend.is_some_and(|next| self.same_scope(next)) {
            self.online(false);
            return;
        }
        let expanded = self.expanded;
        *self = Self {
            expanded,
            ..Self::default()
        };
    }

    pub(super) fn bind(&mut self, backend: &Backend) {
        if !self.same_scope(backend) {
            self.attach(Some(backend));
            self.backend = (!backend.workspace.is_empty()).then(|| backend.clone());
            self.dirty = true;
        } else if self.backend.is_none() && !backend.workspace.is_empty() {
            self.backend = Some(backend.clone());
            self.dirty = true;
        }
    }

    pub(super) fn same_scope(&self, next: &Backend) -> bool {
        self.backend.as_ref().is_some_and(|prev| {
            prev.same_session_scope(next)
                && (self.location_unconfirmed || prev.session_directory == next.session_directory)
        })
    }

    pub(super) fn workspace_id(&self) -> Option<&str> {
        self.backend
            .as_ref()
            .map(|b| b.workspace.as_str())
            .filter(|id| !id.is_empty())
    }

    pub(super) fn online(&mut self, online: bool) {
        if self.online != online {
            self.online = online;
            self.dirty = true;
            if !online {
                self.read = None;
                self.oauth.cancel();
                self.location_unconfirmed = true;
                if let Some(backend) = &mut self.backend
                    && !backend.session.is_empty()
                {
                    backend.session_directory = None;
                }
            }
        }
    }

    pub(super) fn require_revalidation(&mut self) {
        self.online = true;
        self.location_unconfirmed = true;
        self.read = None;
        self.oauth.cancel();
        self.dirty = true;
        if let Some(backend) = &mut self.backend
            && !backend.session.is_empty()
        {
            backend.session_directory = None;
        }
    }

    pub(super) fn request_refresh(&mut self) {
        if !self.online || self.read.is_some() || self.any_toggle_active() {
            return;
        }
        self.failed = false;
        self.action_error = None;
        self.oauth.clear_error();
        self.dirty = true;
    }

    pub(super) fn synchronized(&mut self) {
        if !self.online {
            self.online(true);
        }
    }

    pub(super) fn location_moved(&mut self) {
        self.online = false;
        self.location_unconfirmed = true;
        self.read = None;
        self.oauth.cancel();
        self.dirty = true;
        self.action_error = None;
        if let Some(backend) = &mut self.backend {
            backend.session_directory = None;
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.dirty = true;
    }

    pub(super) fn show(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            if visible {
                self.dirty = true;
            } else {
                self.read = None;
            }
        }
    }

    fn toggle_section(&mut self) {
        self.expanded = !self.expanded;
        if self.expanded {
            self.dirty = true;
        } else {
            self.read = None;
        }
    }

    fn server_busy(&self, server: &str) -> bool {
        self.backend
            .as_ref()
            .is_some_and(|b| barrier::is_active(&Kind::McpServer(server.to_owned()), &b.base))
    }

    fn any_toggle_active(&self) -> bool {
        self.pending_toggles
            .iter()
            .any(|(server, base, _)| barrier::is_active(&Kind::McpServer(server.clone()), base))
            || self.snapshot.as_ref().is_some_and(|snap| {
                snap.servers
                    .iter()
                    .any(|server| self.server_busy(&server.name))
            })
    }

    pub(super) fn toggle_server(&mut self, server: String, connect: bool, wake: &rune::Waker) {
        if !self.online
            || !self.visible
            || !self.expanded
            || self.location_unconfirmed
            || self.unsupported
            || self.write_unsupported
            || self.unconfirmed_servers.contains(&server)
        {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(directory) = self.snapshot.as_ref().map(|s| s.directory.clone()) else {
            return;
        };
        let expected = self
            .confirmed_generations
            .get(&server)
            .copied()
            .unwrap_or(0);
        let Some(guard) = barrier::try_begin(
            Kind::McpServer(server.clone()),
            &backend.base,
            expected,
            self.observer,
            wake.clone(),
        ) else {
            self.unconfirmed_servers.insert(server);
            self.dirty = true;
            return;
        };
        self.action_error = None;
        self.oauth.clear_error();
        self.read = None;
        self.unconfirmed_servers.insert(server.clone());
        self.pending_toggles
            .push((server.clone(), backend.base.clone(), guard.id()));
        platform::spawn(async move {
            let outcome = mcp::toggle_mcp(&backend, &directory, &server, connect).await;
            guard.finish(outcome);
        });
    }

    pub(super) fn start_oauth(
        &mut self,
        server: String,
        integration_id: String,
        wake: &rune::Waker,
    ) {
        if !self.online
            || !self.visible
            || !self.expanded
            || self.location_unconfirmed
            || self.unsupported
            || self.oauth.is_any_active()
            || self.unconfirmed_servers.contains(&server)
            || self.server_busy(&server)
        {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(directory) = self.snapshot.as_ref().map(|s| s.directory.clone()) else {
            return;
        };
        self.action_error = None;
        self.oauth
            .start(server, integration_id, directory, backend, wake);
    }

    pub(super) fn cancel_oauth(&mut self) {
        self.oauth.cancel();
    }

    pub(super) fn poll(
        &mut self,
        now: f64,
        reads: &platform::reads::Reads,
        wake: &rune::Waker,
        tx: &mut Tx,
    ) -> bool {
        let mut changed = false;
        let oauth_poll = self.oauth.poll(now, wake, tx);
        changed |= oauth_poll.changed;
        if oauth_poll.completed {
            self.dirty = true;
        }
        let mut i = 0;
        while i < self.pending_toggles.len() {
            let (server, base, id) = &self.pending_toggles[i];
            let kind = Kind::McpServer(server.clone());
            let _ = barrier::observe(&kind, base, self.observer, wake);
            if let Some(outcome) = barrier::result(&kind, base, *id) {
                let (server, _, _) = self.pending_toggles.remove(i);
                match outcome {
                    Ok(()) => {}
                    Err(ActionError::Unsupported) => self.write_unsupported = true,
                    Err(_) => self.action_error = Some(server.clone()),
                }
                self.unconfirmed_servers.insert(server);
                self.dirty = true;
                changed = true;
            } else {
                i += 1;
            }
        }
        if let Some(backend) = &self.backend
            && let Some(snap) = &self.snapshot
        {
            for server in &snap.servers {
                let kind = Kind::McpServer(server.name.clone());
                let obs = barrier::observe(&kind, &backend.base, self.observer, wake);
                let confirmed = self
                    .confirmed_generations
                    .get(&server.name)
                    .copied()
                    .unwrap_or(0);
                let in_flight_covers = self.read.as_ref().is_some_and(|(_, _, gens)| {
                    gens.get(&server.name).copied().unwrap_or(0) == obs.settled_id
                });
                let already_attempted = self.failed
                    && self
                        .attempted_generations
                        .get(&server.name)
                        .copied()
                        .unwrap_or(0)
                        == obs.settled_id;
                if obs.active || obs.settled_id != confirmed {
                    if self.unconfirmed_servers.insert(server.name.clone()) {
                        changed = true;
                    }
                    if !obs.active && !in_flight_covers && !already_attempted {
                        self.dirty = true;
                    }
                }
            }
        }

        if let Some((_, rx, _)) = &self.read {
            match rx.try_recv() {
                Ok(outcome) => {
                    self.read = None;
                    if !self.dirty {
                        match outcome {
                            ReadOutcome::Snapshot(snap, read_gens) => {
                                let base = self.backend.as_ref().map(|b| b.base.as_str());
                                let mut need_reread = false;
                                for server in &snap.servers {
                                    if matches!(server.status, McpState::Running) {
                                        self.oauth.clear_error_for(&server.name);
                                    }
                                    let at_read = read_gens.get(&server.name).copied().unwrap_or(0);
                                    let live = base.map_or(0, |b| {
                                        barrier::settled_id(
                                            &Kind::McpServer(server.name.clone()),
                                            b,
                                        )
                                    });
                                    let active = base.is_some_and(|b| {
                                        barrier::is_active(&Kind::McpServer(server.name.clone()), b)
                                    });
                                    if !active && live == at_read {
                                        self.confirmed_generations
                                            .insert(server.name.clone(), at_read);
                                        self.unconfirmed_servers.remove(&server.name);
                                    } else {
                                        self.unconfirmed_servers.insert(server.name.clone());
                                        if !active {
                                            need_reread = true;
                                        }
                                    }
                                }
                                if let Some(backend) = &mut self.backend
                                    && !backend.session.is_empty()
                                {
                                    backend.session_directory = Some(snap.directory.clone());
                                }
                                self.snapshot = Some(snap);
                                self.unsupported = false;
                                self.failed = false;
                                self.location_unconfirmed = false;
                                if need_reread {
                                    self.dirty = true;
                                }
                            }
                            ReadOutcome::Unsupported => {
                                self.snapshot = None;
                                self.unsupported = true;
                                self.failed = false;
                                self.location_unconfirmed = false;
                            }
                            ReadOutcome::Failed => self.failed = true,
                        }
                    }
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Closed) => {
                    self.read = None;
                    if !self.dirty {
                        self.failed = true;
                    }
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Empty) => {}
            }
        }

        if self.dirty
            && self.visible
            && self.expanded
            && self.online
            && self.read.is_none()
            && !self.any_toggle_active()
            && let Some(mut backend) = self.backend.clone()
        {
            if self.location_unconfirmed && !backend.session.is_empty() {
                backend.session_directory = None;
            }
            let (cancel, cancelled) = bounded(1);
            let (out, rx) = bounded(1);
            let read_gens = barrier::mcp_generations(&backend.base);
            self.attempted_generations = read_gens.clone();
            self.dirty = false;
            self.read = Some((cancel, rx, read_gens.clone()));
            let (reads, wake) = (reads.clone(), wake.clone());
            platform::spawn(async move {
                let Some(_slot) = reads.background(&cancelled).await else {
                    return;
                };
                if let Some(result) =
                    platform::reads::cancellable(&cancelled, mcp::load_mcp(&backend, None)).await
                {
                    let outcome = match result {
                        Ok(Some(snap)) => ReadOutcome::Snapshot(snap, read_gens),
                        Ok(None) => ReadOutcome::Unsupported,
                        Err(_) => ReadOutcome::Failed,
                    };
                    if out.send(outcome).await.is_ok() {
                        wake();
                    }
                }
            });
            changed = true;
        }
        changed
    }

    #[cfg(test)]
    pub(super) fn reading(&self) -> bool {
        self.read.is_some()
    }
}

fn failed_banner(s: &State, panel: &McpPanel) -> El {
    layout::action_row()
        .child(
            rune_theme_codenomad::feedback::inline_error(t("integrations.line.failed"))
                .key("mcp-load-error"),
        )
        .child(
            layout::button(
                t("settings.providers.refresh"),
                panel.read.is_some() || !panel.online || panel.any_toggle_active(),
                screen::action(&s.input_scope, |s| {
                    s.status_services.mcp.request_refresh();
                }),
            )
            .key("mcp-refresh"),
        )
}

pub(super) fn view(s: &State) -> Option<El> {
    let panel = &s.status_services.mcp;
    panel.backend.as_ref()?;
    let has_error = panel.failed || panel.action_error.is_some();
    let servers = panel.snapshot.as_ref().map(|snap| snap.servers.as_slice());
    if !has_error && (panel.unsupported || servers.map_or(panel.expanded, |list| list.is_empty())) {
        return None;
    }

    let collapsed_summary = if panel.expanded {
        None
    } else {
        servers.filter(|list| !list.is_empty()).map(|list| {
            let running = list
                .iter()
                .filter(|server| matches!(server.status, McpState::Running))
                .count();
            if running == list.len() {
                running.to_string()
            } else {
                format!("{running}/{}", list.len())
            }
        })
    };

    let mut body = col().full_width().separate(Space::Xs);
    if panel.expanded {
        if panel.failed && panel.snapshot.is_none() {
            body = body.child(failed_banner(s, panel));
        }
        if panel.failed && panel.snapshot.is_some() {
            body = body.child(failed_banner(s, panel));
        }
        if let Some(snap) = &panel.snapshot {
            for server in &snap.servers {
                let busy = panel.server_busy(&server.name);
                let oauth_active = panel.oauth.is_active_for(&server.name);
                let running = matches!(server.status, McpState::Running);
                let connecting = matches!(server.status, McpState::Pending);
                let dot_el = if busy || connecting || oauth_active {
                    StatusDot::service(shell::ServiceDot::Pending).build()
                } else {
                    match server.status {
                        McpState::Running => StatusDot::service(shell::ServiceDot::Ready).build(),
                        McpState::Pending => StatusDot::service(shell::ServiceDot::Pending).build(),
                        McpState::NeedsAuth(_) | McpState::NeedsClientRegistration(_) => {
                            StatusDot::new(DotTone::Warning).build()
                        }
                        McpState::Error(_) => StatusDot::service(shell::ServiceDot::Error).build(),
                        McpState::Stopped => StatusDot::service(shell::ServiceDot::Stopped).build(),
                    }
                };
                let display_name = server.display_name();
                let auth_integration = matches!(server.status, McpState::NeedsAuth(_))
                    .then(|| server.integration_id.clone())
                    .flatten();
                let switch_disabled = busy
                    || connecting
                    || oauth_active
                    || (auth_integration.is_some() && panel.oauth.is_any_active())
                    || !panel.online
                    || panel.location_unconfirmed
                    || (panel.write_unsupported && auth_integration.is_none())
                    || panel.unconfirmed_servers.contains(&server.name);
                let server_name = server.name.clone();
                let next_connect = !running;
                let aria =
                    t("instanceServiceStatus.mcp.toggleAriaLabel").replace("{name}", display_name);
                let identity_help = if display_name != server.name {
                    format!("{display_name}\n{}", server.name)
                } else {
                    server.name.clone()
                };
                let row_help = match &server.status {
                    McpState::Error(Some(err)) => format!("{identity_help}\n{err}"),
                    McpState::Error(None) => format!(
                        "{identity_help}\n{}",
                        t("instanceServiceStatus.plugins.runtime.failed")
                    ),
                    McpState::NeedsAuth(Some(err)) => format!("{identity_help}\n{err}"),
                    McpState::NeedsAuth(None) => format!(
                        "{identity_help}\n{}",
                        t("instanceServiceStatus.mcp.status.needsAuth")
                    ),
                    McpState::NeedsClientRegistration(Some(err)) => {
                        format!("{identity_help}\n{err}")
                    }
                    McpState::NeedsClientRegistration(None) => format!(
                        "{identity_help}\n{}",
                        t("instanceServiceStatus.mcp.status.needsClientRegistration")
                    ),
                    McpState::Pending => format!(
                        "{identity_help}\n{}",
                        t("instanceServiceStatus.mcp.status.pending")
                    ),
                    McpState::Running | McpState::Stopped => identity_help,
                };
                let toggle_auth_integration = auth_integration.clone();
                let mut item = rune_theme_codenomad::status_panel::mcp_server_card(
                    &row_help,
                    shell::service_row(
                        Some(dot_el),
                        display_name,
                        [
                            rune_theme_codenomad::selection_controls::Switch::new(&aria, running)
                                .compact()
                                .disabled(switch_disabled)
                                .on_toggle(screen::action(&s.input_scope, move |s| {
                                    let wake = s.wake.clone();
                                    if let Some(int_id) = toggle_auth_integration.clone() {
                                        s.status_services.mcp.start_oauth(
                                            server_name.clone(),
                                            int_id,
                                            &wake,
                                        );
                                    } else {
                                        s.status_services.mcp.toggle_server(
                                            server_name.clone(),
                                            next_connect,
                                            &wake,
                                        );
                                    }
                                }))
                                .build()
                                .key(format!("mcp-switch-{}", server.name)),
                        ],
                    ),
                );
                if oauth_active {
                    let mut actions = layout::action_row().child(
                        rune_theme_codenomad::status_panel::mcp_status_note(
                            t("settings.providers.oauth.waitingTitle"),
                            false,
                        )
                        .key(format!("mcp-status-{}", server.name)),
                    );
                    if let Some(url) = panel.oauth.launch_blocked_url(&server.name) {
                        let open_url = url.to_owned();
                        actions = actions.child(
                            layout::button_tx(
                                t("settings.providers.oauth.openPage"),
                                false,
                                screen::action_tx(&s.input_scope, move |s, tx| {
                                    s.status_services.mcp.oauth.open_url(&open_url, tx);
                                }),
                            )
                            .key(format!("mcp-oauth-open-{}", server.name)),
                        );
                    }
                    actions = actions.child(
                        layout::button(
                            t("settings.providers.oauth.cancelWait"),
                            false,
                            screen::action(&s.input_scope, |s| {
                                s.status_services.mcp.cancel_oauth();
                            }),
                        )
                        .key(format!("mcp-oauth-cancel-{}", server.name)),
                    );
                    item = item.child(actions);
                } else {
                    match &server.status {
                        McpState::Pending => {
                            item = item.child(
                                rune_theme_codenomad::status_panel::mcp_status_note(
                                    t("instanceServiceStatus.mcp.status.pending"),
                                    false,
                                )
                                .key(format!("mcp-status-{}", server.name)),
                            );
                        }
                        McpState::NeedsAuth(err) => {
                            if let Some(int_id) = auth_integration {
                                let auth_disabled = busy
                                    || panel.oauth.is_any_active()
                                    || !panel.online
                                    || panel.location_unconfirmed
                                    || panel.unconfirmed_servers.contains(&server.name);
                                let srv = server.name.clone();
                                item = item.child(
                                    layout::action_row()
                                        .child(
                                            rune_theme_codenomad::status_panel::mcp_status_note(
                                                t("instanceServiceStatus.mcp.status.needsAuth"),
                                                true,
                                            )
                                            .key(format!("mcp-status-{}", server.name)),
                                        )
                                        .child(
                                            layout::button(
                                                t("authRecovery.signIn"),
                                                auth_disabled,
                                                screen::action(&s.input_scope, move |s| {
                                                    let wake = s.wake.clone();
                                                    s.status_services.mcp.start_oauth(
                                                        srv.clone(),
                                                        int_id.clone(),
                                                        &wake,
                                                    );
                                                }),
                                            )
                                            .key(format!("mcp-signin-{}", server.name)),
                                        ),
                                );
                            } else {
                                item = item.child(
                                    rune_theme_codenomad::status_panel::mcp_status_note(
                                        t("instanceServiceStatus.mcp.status.needsAuth"),
                                        true,
                                    )
                                    .key(format!("mcp-status-{}", server.name)),
                                );
                                if let Some(message) = err.as_deref() {
                                    item = item.child(
                                        rune_theme_codenomad::feedback::inline_error(message)
                                            .key(format!("mcp-error-{}", server.name)),
                                    );
                                }
                            }
                        }
                        McpState::NeedsClientRegistration(err) => {
                            item = item.child(
                                rune_theme_codenomad::status_panel::mcp_status_note(
                                    t("instanceServiceStatus.mcp.status.needsClientRegistration"),
                                    true,
                                )
                                .key(format!("mcp-status-{}", server.name)),
                            );
                            if let Some(message) = err.as_deref() {
                                item = item.child(
                                    rune_theme_codenomad::feedback::inline_error(message)
                                        .key(format!("mcp-error-{}", server.name)),
                                );
                            }
                        }
                        McpState::Error(err) => {
                            let message = err.as_deref().unwrap_or_else(|| {
                                t("instanceServiceStatus.plugins.runtime.failed")
                            });
                            item = item.child(
                                rune_theme_codenomad::feedback::inline_error(message)
                                    .key(format!("mcp-error-{}", server.name)),
                            );
                        }
                        McpState::Running | McpState::Stopped => {}
                    }
                }
                if let Some(oauth_err) = panel.oauth.error_for(&server.name) {
                    item = item.child(
                        rune_theme_codenomad::feedback::inline_error(oauth_err)
                            .key(format!("mcp-oauth-error-{}", server.name)),
                    );
                }
                body = body.child(item.key(format!("mcp-row-{}", server.name)));
            }
        }
        if let Some(name) = &panel.action_error {
            let msg = t("instanceServiceStatus.mcp.toggleError").replace("{name}", name);
            body = body
                .child(rune_theme_codenomad::feedback::inline_error(&msg).key("mcp-action-error"));
        }
    }
    let title = t("instanceShell.rightPanel.sections.mcp");
    let info = crate::shell::right_panel::section_info_tip(
        s,
        "status-mcp-info",
        MCP_INFO_KEY,
        title,
        t("instanceShell.rightPanel.sections.mcp.tooltip"),
    );
    Some(crate::shell::right_panel::status_section_with_header(
        s,
        "status-mcp",
        title,
        panel.expanded,
        None,
        collapsed_summary.as_deref(),
        Some(info),
        panel.expanded.then_some(body),
        screen::action(&s.input_scope, |s| {
            s.status_services.mcp.toggle_section();
            crate::shell::right_panel::close_info_tip(s, MCP_INFO_KEY);
        }),
    ))
}
