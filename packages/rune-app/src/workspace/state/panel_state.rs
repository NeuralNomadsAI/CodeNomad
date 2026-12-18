mod detached;
mod mission_panel;
mod mission_sync;

pub(crate) use detached::{
    deliver_detached_events, detached_workspace_ids, has_detached_panels,
    has_unopened_detached_panels, reconcile_detached_online, set_detached_online,
    stop_unlisted_detached,
};
pub(super) use mission_panel::follow_mission_conversation;
pub(crate) use mission_panel::{
    close_mission_reader, mission_confirmation, mission_delete_open, mission_has_reader,
    mission_navigation_still_valid, mission_panel, mission_reader, mission_supported,
    missions_composing, restore_mission_reader_focus, retry_stale_mission_follow,
};
pub(crate) use mission_sync::mission_event;
#[cfg(test)]
pub(crate) use mission_sync::mission_observation_project;
pub(super) use mission_sync::{drain_mission_goal_errors, poll_missions};

use super::{State, Tab, Ui};
use crate::workspace::RightPanelTab;

impl Ui {
    pub(crate) fn set_file_wrap(&mut self, wrap: bool) {
        self.file_wrap = Some(wrap);
        self.changed();
    }

    pub(crate) fn right_panel_is_status(&self) -> bool {
        view_state(self).is_some_and(|view| view.right_panel == RightPanelTab::Status)
    }
}

#[cfg(all(any(test, feature = "test-support"), not(target_arch = "wasm32")))]
pub fn file_wrap(s: &State) -> bool {
    s.shell.file_wrap
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub fn toggle_file_wrap(s: &mut State) {
    s.shell.file_wrap = !s.shell.file_wrap;
    if let Some(ui) = &mut s.workspace {
        ui.set_file_wrap(s.shell.file_wrap);
    }
}

pub fn panel_width(s: &mut State, index: usize, width: u16) {
    if let Some(ui) = &mut s.workspace
        && ui.panel_widths[index] != Some(width)
    {
        #[cfg(target_arch = "wasm32")]
        super::super::panel_layout::save_browser(index, width);
        ui.panel_widths[index] = Some(width);
        ui.persistence
            .save_panel_widths(ui.panel_widths, s.wake.clone());
        ui.changed();
    }
}

fn view_state(ui: &Ui) -> Option<&super::super::ViewState> {
    match &ui.entries[ui.active].saved {
        Tab::Workspace(saved) => Some(&saved.view),
        Tab::Blank | Tab::SideCar(_) => None,
    }
}

#[cfg(test)]
pub fn files_tab(s: &State) -> bool {
    right_panel_tab(s) == RightPanelTab::Files
}

#[cfg(any(test, all(feature = "test-support", not(target_arch = "wasm32"))))]
pub fn set_files_tab(s: &mut State, files: bool) {
    set_right_panel_tab(
        s,
        if files {
            RightPanelTab::Files
        } else {
            RightPanelTab::Status
        },
    );
}

pub(crate) fn right_panel_tab(s: &State) -> RightPanelTab {
    let Some(ui) = s.workspace.as_ref() else {
        // Without a workspace tab manager (shell gallery / direct-chat fixtures),
        // tab switches cannot persist and no workspace Git/Files owner is mounted.
        return RightPanelTab::Status;
    };
    let saved = view_state(ui)
        .map(|view| view.right_panel)
        .unwrap_or_default();
    if saved == RightPanelTab::Missions && !mission_supported(s) {
        RightPanelTab::Files
    } else {
        saved
    }
}

pub(crate) fn set_right_panel_tab(s: &mut State, tab: RightPanelTab) {
    let Some(ui) = &mut s.workspace else { return };
    if let Tab::Workspace(saved) = &mut ui.entries[ui.active].saved
        && saved.view.right_panel != tab
    {
        saved.view.right_panel = tab;
        if tab == RightPanelTab::Files {
            saved.view.files_mode.get_or_insert("workspace");
        }
        ui.changed();
    }
}

fn invalidate_owned_directories(s: &mut State, workspace_id: &str) -> bool {
    let launcher = s.screen.launcher();
    let mut cleared = false;
    if let Some(ui) = s.workspace.as_mut() {
        for entry in &mut ui.entries {
            if super::strip::matches_launcher(entry, launcher)
                && (entry
                    .owned_directories
                    .as_ref()
                    .is_some_and(|(id, _)| id == workspace_id)
                    || entry
                        .project
                        .as_ref()
                        .is_some_and(|project| project.id == workspace_id))
            {
                cleared |= entry.invalidate_owned_directories();
            }
        }
    }
    cleared
}

pub fn restore_files_mode(s: &mut State) {
    if let Some(mode) = s
        .workspace
        .as_ref()
        .and_then(view_state)
        .and_then(|view| view.files_mode)
        .and_then(crate::git::Mode::restore)
    {
        crate::git::set_mode(s, mode);
    }
}

pub fn capture_files_mode(s: &mut State) {
    if s.git.owner.is_none() {
        return;
    }
    let mode = crate::git::mode(s);
    let Some(ui) = &mut s.workspace else { return };
    if let Tab::Workspace(saved) = &mut ui.entries[ui.active].saved
        && (saved.view.files_mode.is_some() || mode != crate::git::Mode::Workspace)
        && saved.view.files_mode != Some(mode.key())
    {
        saved.view.files_mode = Some(mode.key());
        ui.changed();
    }
}
