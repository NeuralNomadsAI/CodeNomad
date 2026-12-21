//! Right-panel Status: MCP Servers and Plugins sections coordinator.
use crate::{State, backend::Backend};
use codenomad_client::transport::WorkspaceEvent;
use rune::El;

mod barrier;
mod mcp;
mod mcp_oauth;
mod plugins;
mod plugins_cards;
mod plugins_view;
pub(super) use plugins_view::catalog::layers as integration_layers;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod integration_recovery_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod integration_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod mcp_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub(crate) struct Services {
    mcp: mcp::McpPanel,
    pub(crate) plugins: plugins::PluginsPanel,
    pub(crate) automations: super::status_automations::AutomationsPanel,
    pub(super) goal: super::status_goal::Panel,
    pub(crate) background_shells: super::status_background_shells::BackgroundShellsPanel,
    pub(crate) jobs: super::status_jobs::JobsPanel,
    pub(crate) customize: super::right_panel_customize::CustomizationState,
    pub(crate) tokens_expanded: bool,
    pub(super) open_info: Option<&'static str>,
}

impl Default for Services {
    fn default() -> Self {
        Self {
            mcp: mcp::McpPanel::default(),
            plugins: plugins::PluginsPanel::default(),
            automations: super::status_automations::AutomationsPanel::default(),
            goal: super::status_goal::Panel::default(),
            background_shells: super::status_background_shells::BackgroundShellsPanel::default(),
            jobs: super::status_jobs::JobsPanel::default(),
            customize: super::right_panel_customize::CustomizationState::default(),
            tokens_expanded: true,
            open_info: None,
        }
    }
}

impl Services {
    pub(crate) fn hide_goal(&mut self) {
        self.goal.hide();
    }

    #[cfg(test)]
    pub(super) fn set_test_mcp(
        &mut self,
        expanded: bool,
        snapshot: Option<codenomad_client::plugins::mcp::McpSnapshot>,
    ) {
        self.mcp.expanded = expanded;
        self.mcp.snapshot = snapshot;
    }

    #[cfg(test)]
    pub(super) fn set_test_plugins(
        &mut self,
        expanded: bool,
        unsupported: bool,
        snapshot: Option<codenomad_client::plugins::Snapshot>,
    ) {
        self.plugins.expanded = expanded;
        self.plugins.unsupported = unsupported;
        self.plugins.snapshot = snapshot;
    }

    pub(crate) fn switch_session(&mut self, backend: &Backend) {
        self.mcp.switch_session(backend);
        self.plugins.switch_session(backend);
        self.automations.bind(backend);
        self.goal.bind(Some(backend));
        self.background_shells.switch_session(backend);
        self.jobs.switch_session(backend);
    }

    pub(crate) fn attach(&mut self, backend: Option<&Backend>) {
        if backend.is_none_or(|next| !self.same_scope(next)) {
            self.customize.reset_for_scope_change();
        }
        self.mcp.attach(backend);
        self.plugins.attach(backend);
        self.automations.attach(backend);
        self.goal.online(false);
        self.goal.bind(backend);
        self.background_shells.attach(backend);
        self.jobs.attach(backend);
    }

    pub(crate) fn bind(&mut self, backend: &Backend) {
        if !self.same_scope(backend) {
            self.customize.reset_for_scope_change();
        }
        self.mcp.bind(backend);
        self.plugins.bind(backend);
        self.automations.bind(backend);
        self.goal.bind(Some(backend));
        self.background_shells.bind(backend);
        self.jobs.bind(backend);
    }

    pub(crate) fn same_scope(&self, backend: &Backend) -> bool {
        self.mcp.same_scope(backend) && self.plugins.same_scope(backend)
    }

    pub(crate) fn workspace_id(&self) -> Option<&str> {
        self.plugins
            .workspace_id()
            .or_else(|| self.mcp.workspace_id())
    }

    pub(crate) fn online(&mut self, online: bool) {
        self.mcp.online(online);
        self.plugins.online(online);
        self.automations.online(online);
        self.goal.online(online);
        self.background_shells.online(online);
        self.jobs.online(online);
    }

    pub(crate) fn synchronized(&mut self) {
        self.mcp.synchronized();
        self.plugins.synchronized();
        self.automations.synchronized();
        self.goal.online(true);
        self.background_shells.synchronized();
        self.jobs.synchronized();
    }

    pub(crate) fn location_moved(&mut self) {
        self.customize.reset_for_scope_change();
        self.mcp.location_moved();
        self.plugins.location_moved();
        self.automations.invalidate();
        self.goal.location_moved();
        self.background_shells.location_moved();
        self.jobs.location_moved();
    }

    pub(crate) fn invalidate_mcp(&mut self) {
        self.mcp.invalidate();
    }

    pub(crate) fn cancel_mcp_oauth(&mut self) {
        self.mcp.cancel_oauth();
    }

    pub(crate) fn invalidate_plugins(&mut self, directory: Option<&str>) {
        self.plugins.invalidate(directory);
        self.goal.invalidate_for_directory(directory);
    }

    pub(crate) fn invalidate_services_config(&mut self) {
        self.plugins.invalidate(None);
        self.mcp.invalidate();
    }

    pub(crate) fn confirm_open(&self) -> bool {
        self.plugins.confirm_remove.is_some()
            || self.plugins.open_overflow_key.is_some()
            || self.plugins.integration_actions.catalog_open
            || self.plugins.integration_actions.confirm_open()
            || self.automations.confirm_open()
            || self.background_shells.confirm_open()
    }

    pub(crate) fn dismiss_confirm(&mut self, tx: &mut rune::Tx) -> bool {
        if self.background_shells.dismiss_confirm(tx) {
            return true;
        }
        if self.dismiss_customization(tx) {
            return true;
        }
        if self.automations.dismiss_confirm(tx) {
            return true;
        }
        if self.plugins.dismiss_actions(tx) {
            return true;
        }
        self.plugins.cancel_remove_confirm(tx)
    }

    pub(crate) fn event(&mut self, event: &WorkspaceEvent) {
        match event {
            WorkspaceEvent::PluginsChanged { directory, .. } => {
                self.invalidate_plugins(directory.as_deref());
            }
            WorkspaceEvent::SessionGoalChanged {
                workspace_id,
                session_id,
                snapshot,
            } => {
                self.goal.changed(workspace_id, session_id, snapshot);
            }
            WorkspaceEvent::IntegrationsChanged {
                workspace_id,
                session_id: None,
                directory,
            } if self.plugins.workspace_id() == Some(workspace_id.as_str()) => {
                self.plugins.invalidate_integrations(directory.as_deref());
            }
            WorkspaceEvent::IntegrationsChanged {
                workspace_id,
                session_id: Some(session_id),
                ..
            } if self.plugins.backend.as_ref().is_some_and(|backend| {
                backend.workspace == *workspace_id && backend.session == *session_id
            }) =>
            {
                self.plugins.revoke_integration_consent()
            }
            WorkspaceEvent::IntegrationCatalogChanged { fetched_at } => {
                self.plugins.integration_catalog_changed(fetched_at)
            }
            WorkspaceEvent::McpStatusChanged { .. } => {
                self.mcp.invalidate();
            }
            WorkspaceEvent::ServicesConfigChanged { .. } => {
                self.plugins.invalidate(None);
                self.mcp.invalidate();
            }
            WorkspaceEvent::ShellExited { workspace_id } => {
                if self.automations.workspace_id() == Some(workspace_id.as_str()) {
                    self.automations.note_shell_exited();
                }
                if self
                    .background_shells
                    .backend
                    .as_ref()
                    .is_some_and(|b| b.workspace == *workspace_id)
                {
                    self.background_shells.invalidate();
                }
            }
            WorkspaceEvent::SessionJobsChanged {
                workspace_id,
                session_id,
            } => {
                self.jobs.note_changed(workspace_id, session_id);
            }
            WorkspaceEvent::NativeStreamStatus { connected, .. } => {
                if *connected {
                    self.mcp.require_revalidation();
                    self.plugins.require_revalidation();
                    self.automations.online(true);
                    self.automations.invalidate();
                    self.goal.online(true);
                    self.goal.invalidate();
                    self.background_shells.online(true);
                    self.background_shells.invalidate();
                    self.jobs.invalidate_on_reconnect();
                } else {
                    self.online(false);
                }
            }
            WorkspaceEvent::Stopped { .. } => {
                self.online(false);
            }
            WorkspaceEvent::SessionMoved { .. } => {
                self.location_moved();
            }
            _ => {}
        }
    }

    pub(crate) fn show(&mut self, visible: bool) {
        let cfg = super::right_panel_customize::current();
        self.mcp
            .show(visible && !cfg.is_section_hidden(super::right_panel_customize::SECTION_MCP));
        self.plugins
            .show(visible && !cfg.is_section_hidden(super::right_panel_customize::SECTION_PLUGINS));
        self.automations.show(
            visible && !cfg.is_section_hidden(super::right_panel_customize::SECTION_AUTOMATIONS),
        );
        self.background_shells.show(
            visible
                && !cfg
                    .is_section_hidden(super::right_panel_customize::SECTION_BACKGROUND_PROCESSES),
        );
        self.jobs
            .show(visible && !cfg.is_section_hidden(super::right_panel_customize::SECTION_JOBS));
        if !visible {
            self.goal.hide();
            self.open_info = None;
            self.customize.section_drag.cancel();
        }
    }

    pub(crate) fn close_customization(&mut self) -> bool {
        self.customize.confirm_disable_missions = false;
        std::mem::take(&mut self.customize.popover_open)
    }

    fn dismiss_customization(&mut self, tx: &mut rune::Tx) -> bool {
        if self.customize.confirm_disable_missions {
            self.customize.confirm_disable_missions = false;
            tx.return_focus("customize-tab-missions", tx.focus_visible());
            tx.instant();
            return true;
        }
        if !self.close_customization() {
            return false;
        }
        tx.return_focus("right-panel-customize-toggle", tx.focus_visible());
        true
    }

    pub(super) fn attached(&self) -> bool {
        self.mcp.backend.is_some() || self.plugins.backend.is_some()
    }

    pub(super) fn supports(&self, capability: &str) -> bool {
        self.mcp
            .backend
            .as_ref()
            .or(self.plugins.backend.as_ref())
            .is_some_and(|backend| backend.client.supports(capability))
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(in crate::shell) fn fold_mcp(&mut self) {
        self.mcp.expanded = false;
    }
}

pub(crate) fn poll(s: &mut State, now: f64, tx: &mut rune::Tx) -> bool {
    if let crate::Screen::Launcher(launcher) = &s.screen {
        if let Some(backend) = launcher.project_backend() {
            if !s.status_services.same_scope(&backend) {
                s.status_services.bind(&backend);
                s.status_services.online(true);
            }
        } else {
            s.status_services.attach(None);
        }
    }
    let panel_visible = super::right_panel_visible(s) && !crate::preview::is_active_sidecar(s);
    let customization_closed = !panel_visible && s.status_services.close_customization();
    let status_visible = panel_visible
        && !s.panel_scripts.covers_status()
        && super::right_panel::effective_active_tab(s) == crate::workspace::RightPanelTab::Status;
    s.status_services.show(status_visible);
    let fallback_dir = s
        .screen
        .launcher()
        .and_then(|l| l.project.as_ref())
        .map(|p| p.path.clone());
    let mcp_changed = s.status_services.mcp.poll(now, &s.reads, &s.wake, tx);
    let missions_activation_changed = super::right_panel_customize::poll(s);
    let plugins_changed = s.status_services.plugins.poll(now, &s.reads, &s.wake, tx);
    if let Some((key, error)) = s
        .status_services
        .plugins
        .integration_actions
        .take_feedback()
    {
        super::notifications::emit_outcome(
            s,
            super::notifications::Category::Opencode,
            None,
            crate::strings::t(key),
            error,
        );
    }
    let automations_changed =
        s.status_services
            .automations
            .poll(s.phase.running(), &s.reads, &s.wake, tx);
    let goal_visible = super::status_goal::is_visible(s);
    let goal_changed = super::status_goal::poll(s, goal_visible);
    let shells_changed = s.status_services.background_shells.poll(
        now,
        s.phase.running(),
        fallback_dir.as_deref(),
        &s.reads,
        &s.wake,
        tx,
    );
    let jobs_changed = s.status_services.jobs.poll(
        now,
        crate::chat::reader::placement_pending(s),
        &s.reads,
        &s.wake,
        tx,
    );
    if let Some(backend) = s.status_services.jobs.take_unauthorized() {
        super::handle_unauthorized(s, &backend);
    }
    customization_closed
        || mcp_changed
        || plugins_changed
        || missions_activation_changed
        || automations_changed
        || goal_changed
        || shells_changed
        || jobs_changed
}

pub(super) fn watch_customization(s: &State, cx: &rune::Cx<State>, shell: El) -> El {
    if !s.status_services.customize.popover_open {
        return shell;
    }
    let bounds = [
        cx.layout("right-panel-customize-toggle"),
        cx.layout("right-panel-customization-popover"),
    ];
    shell
        .on_any_press(move |s: &mut State, _, p, tx| {
            let inside = bounds.into_iter().flatten().any(|[x, y, w, h]| {
                (x..x + w).contains(&p.window_x) && (y..y + h).contains(&p.window_y)
            });
            if inside || !s.status_services.close_customization() {
                tx.live_only();
            }
        })
        .on_key_preview(|s: &mut State, event, tx| {
            event.mods == rune::Mods::default()
                && event.key == rune::Key::Escape
                && !tx.key_repeat()
                && s.status_services.dismiss_customization(tx)
        })
}

pub(super) fn view_mcp(s: &State) -> Option<El> {
    if crate::chat::reader::placement_pending(s) {
        return None;
    }
    mcp::view(s)
}

pub(super) fn view_plugins(s: &State) -> Option<El> {
    if crate::chat::reader::placement_pending(s) {
        return None;
    }
    plugins_view::view(s)
}

#[cfg(test)]
pub(super) fn view(s: &State) -> impl IntoIterator<Item = El> {
    [mcp::view(s), plugins_view::view(s)].into_iter().flatten()
}
