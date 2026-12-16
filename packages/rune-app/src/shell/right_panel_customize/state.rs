//! Runtime UI state and Missions global activation orchestration for right-panel customization.

use super::persistence::mutate;
use crate::{State, backend::Backend, platform, strings::t, workspace::RightPanelTab};
use codenomad_client::{
    Receiver, TryRecvError, bounded,
    plugins::{self, ActionError, ActivationResult, MISSIONS_PLUGIN_ID, Scope},
};
use rune_theme_codenomad::{catalogue, status_panel, toggle_sweep::Sweep};

pub(super) struct MissionsActivationFlight {
    pub(super) backend: Backend,
    pub(super) enabled: bool,
    pub(super) rx: Receiver<Result<ActivationResult, ActionError>>,
}

pub(crate) struct CustomizationState {
    pub(crate) popover_open: bool,
    pub(crate) status_group_expanded: bool,
    pub(crate) section_drag: status_panel::SectionDragState,
    pub(crate) tab_strip: rune_theme_codenomad::tabs::scroll::TabStripState,
    pub(crate) confirm_disable_missions: bool,
    pub(super) missions_activation: Option<MissionsActivationFlight>,
    pub(super) queued_missions_activation: Option<(Backend, String, bool)>,
    pub(super) sweep: Sweep<Visibility>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Visibility {
    Tab(RightPanelTab),
    Section(&'static str),
}

impl Default for CustomizationState {
    fn default() -> Self {
        Self {
            popover_open: false,
            status_group_expanded: true,
            section_drag: status_panel::SectionDragState::default(),
            tab_strip: rune_theme_codenomad::tabs::scroll::TabStripState::with_scroll_key(
                "right-panel-tabs-scroll",
            ),
            confirm_disable_missions: false,
            missions_activation: None,
            queued_missions_activation: None,
            sweep: Sweep::default(),
        }
    }
}

impl CustomizationState {
    pub(in crate::shell) fn reset_for_scope_change(&mut self) {
        self.confirm_disable_missions = false;
        self.missions_activation = None;
        self.queued_missions_activation = None;
        self.section_drag.cancel();
        self.tab_strip.cancel_drag();
    }

    pub(crate) fn handle_section_drag(
        &mut self,
        section_id: &'static str,
        displayed: &[&str],
        drag: status_panel::SectionDrag,
    ) {
        self.section_drag.handle(section_id, drag, |dir| {
            mutate(|cfg| cfg.move_status_section(displayed, section_id, dir));
        });
    }
}

pub(super) fn missions_activation_target(s: &State) -> Option<(Backend, String)> {
    let (backend, panel_dir) = match s.status_services.plugins.active_target() {
        Some((backend, dir)) => (backend.clone(), dir),
        None => (s.screen.launcher().and_then(|l| l.project_backend())?, None),
    };
    if !codenomad_client::history::valid_id(&backend.workspace) {
        return None;
    }
    let directory = panel_dir
        .or_else(|| {
            s.screen
                .launcher()
                .and_then(|l| l.project.as_ref())
                .filter(|p| p.id == backend.workspace)
                .map(|p| p.path.as_str())
        })
        .or_else(|| crate::workspace::active_workspace(s).map(|(_, w)| w.folder.as_str()))
        .filter(|dir| codenomad_client::absolute_server_path(dir))?
        .to_owned();
    Some((backend, directory))
}

pub(super) fn same_missions_target(s: &State, backend: &Backend) -> bool {
    let current = s
        .status_services
        .plugins
        .active_target()
        .map(|(b, _)| b.clone())
        .or_else(|| s.screen.launcher().and_then(|l| l.project_backend()));
    current.is_some_and(|current_backend| {
        current_backend.base == backend.base
            && current_backend.workspace == backend.workspace
            && current_backend.client.same_connection(&backend.client)
    })
}

fn start_missions_activation(s: &mut State, backend: Backend, directory: String, enabled: bool) {
    let (tx, rx) = bounded(1);
    let wake = s.wake.clone();
    let req_backend = backend.clone();
    s.status_services.customize.missions_activation = Some(MissionsActivationFlight {
        backend,
        enabled,
        rx,
    });
    platform::spawn(async move {
        let outcome = plugins::set_activation(
            &req_backend,
            &directory,
            MISSIONS_PLUGIN_ID,
            Scope::Global,
            enabled,
            true,
        )
        .await;
        let _ = tx.send(outcome).await;
        wake();
    });
}

pub(super) fn dispatch_missions_activation(s: &mut State, enabled: bool) {
    let Some((backend, directory)) = missions_activation_target(s) else {
        return;
    };
    if s.status_services.customize.missions_activation.is_some() {
        s.status_services.customize.queued_missions_activation =
            Some((backend, directory, enabled));
    } else {
        start_missions_activation(s, backend, directory, enabled);
    }
}

pub(super) fn missions_save_error_message() -> String {
    catalogue::format(
        crate::strings::locale(),
        "instanceServiceStatus.plugins.errors.save",
        &[
            ("name", t("instanceShell.rightPanel.tabs.missions")),
            ("scope", t("instanceServiceStatus.plugins.scope.global")),
        ],
    )
}

pub(in crate::shell) fn poll(s: &mut State) -> bool {
    let outcome = match s.status_services.customize.missions_activation.as_ref() {
        Some(flight) => match flight.rx.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Closed) => Some(Err(ActionError::Failed)),
            Err(TryRecvError::Empty) => None,
        },
        None => None,
    };
    let Some(outcome) = outcome else {
        return false;
    };
    let flight = s
        .status_services
        .customize
        .missions_activation
        .take()
        .unwrap();
    if same_missions_target(s, &flight.backend) {
        if outcome.is_err() {
            super::super::notifications::emit_from(
                s,
                flight.backend.clone(),
                super::super::notifications::Category::Opencode,
                missions_save_error_message(),
                true,
            );
        }
        s.status_services.plugins.apply_missions_activation(
            &flight.backend,
            flight.enabled,
            outcome,
        );
    }
    if let Some((q_backend, q_dir, q_enabled)) = s
        .status_services
        .customize
        .queued_missions_activation
        .take()
        && same_missions_target(s, &q_backend)
    {
        start_missions_activation(s, q_backend, q_dir, q_enabled);
    }
    true
}
