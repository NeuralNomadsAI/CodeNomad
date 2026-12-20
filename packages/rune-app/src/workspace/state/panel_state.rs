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

use super::{State, Tab, Tx, Ui};
use crate::workspace::RightPanelTab;

const SCROLL_PERSIST_DEBOUNCE_SECS: f64 = 2.0;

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
    let mut cleared = false;
    if let Some(ui) = s.workspace.as_mut() {
        for entry in &mut ui.entries {
            if super::strip::matches_launcher(entry, &s.screen)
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
    let pending = if let (Some(ui), Some(files)) = (s.workspace.as_mut(), s.files.as_ref())
        && !files.stopped
        && let Some(entry) = ui.entries.get_mut(ui.active)
        && let Tab::Workspace(saved) = &entry.saved
        && entry.restore_open_file.is_some()
    {
        if files.reader.target().is_some() {
            entry.restore_open_file = None;
            None
        } else if saved.active_session_id.as_deref().is_none_or(|expected| {
            entry
                .binding
                .as_ref()
                .is_some_and(|binding| binding.session == expected)
        }) {
            entry.restore_open_file.take()
        } else {
            None
        }
    } else {
        None
    };
    if let Some(file) = pending
        && let Some(files) = s.files.as_mut()
    {
        files.open_restored(
            file.directory,
            file.path,
            file.session_preview,
            file.source,
            file.scroll_y,
        );
    }
}

fn valid_open_file_target(directory: &str, path: &str) -> bool {
    codenomad_client::absolute_server_path(directory)
        && !directory.chars().any(char::is_control)
        && !path.trim().is_empty()
        && !path.chars().any(char::is_control)
}

pub fn capture_files_mode(s: &mut State) {
    capture_surfaces(s, None);
}

pub fn poll_surface_capture(s: &mut State, now: f64, tx: &mut Tx) {
    capture_surfaces(s, Some((now, tx)));
}

fn capture_surfaces(s: &mut State, debounce: Option<(f64, &mut Tx)>) {
    let git_mode = s.git.owner.is_some().then(|| crate::git::mode(s));
    let launcher = s.screen.is_launcher();
    if git_mode.is_none() && s.files.is_none() && launcher {
        return;
    }
    let Some(mut ui) = s.workspace.take() else {
        return;
    };
    let mut changed = false;
    if let Some(entry) = ui.entries.get_mut(ui.active)
        && let Tab::Workspace(saved) = &mut entry.saved
    {
        if let Some(mode) = git_mode
            && (saved.view.files_mode.is_some() || mode != crate::git::Mode::Workspace)
            && saved.view.files_mode != Some(mode.key())
        {
            saved.view.files_mode = Some(mode.key());
            changed = true;
        }
        if let Some(files) = s.files.as_ref()
            && !files.stopped
            && entry.restore_open_file.is_none()
        {
            match (files.reader.target(), saved.view.open_file.as_mut()) {
                (None, None) => {
                    entry.pending_scroll_y = None;
                }
                (None, Some(_)) => {
                    saved.view.open_file = None;
                    entry.pending_scroll_y = None;
                    changed = true;
                }
                (Some(target), Some(existing))
                    if existing.directory == target.directory && existing.path == target.path =>
                {
                    let source = files.presentation.source;
                    let session_preview = files.session_preview();
                    let scroll_y = files.active_scroll_y();
                    if existing.source != source || existing.session_preview != session_preview {
                        existing.source = source;
                        existing.session_preview = session_preview;
                        existing.scroll_y = scroll_y;
                        entry.pending_scroll_y = None;
                        changed = true;
                    } else if existing.scroll_y == scroll_y {
                        entry.pending_scroll_y = None;
                    } else if let Some((now, tx)) = debounce {
                        if entry.pending_scroll_y != Some(scroll_y) {
                            entry.pending_scroll_y = Some(scroll_y);
                            entry.pending_scroll_due = now + SCROLL_PERSIST_DEBOUNCE_SECS;
                            tx.wake_at(entry.pending_scroll_due);
                        } else if now >= entry.pending_scroll_due {
                            existing.scroll_y = scroll_y;
                            entry.pending_scroll_y = None;
                            changed = true;
                        } else {
                            tx.wake_at(entry.pending_scroll_due);
                        }
                    } else {
                        existing.scroll_y = scroll_y;
                        entry.pending_scroll_y = None;
                        changed = true;
                    }
                }
                (Some(target), _) => {
                    entry.pending_scroll_y = None;
                    if valid_open_file_target(&target.directory, &target.path) {
                        saved.view.open_file = Some(super::super::SavedOpenFile {
                            directory: target.directory.clone(),
                            path: target.path.clone(),
                            source: files.presentation.source,
                            session_preview: files.session_preview(),
                            scroll_y: files.active_scroll_y(),
                        });
                        changed = true;
                    } else if saved.view.open_file.is_some() {
                        saved.view.open_file = None;
                        changed = true;
                    }
                }
            }
        }
        if !launcher && !entry.restore_preview {
            let preview_open = saved
                .active_session_id
                .as_deref()
                .is_some_and(|sid| crate::preview::is_open_for_session(s, sid, &entry.key));
            if saved.view.preview_open != preview_open {
                saved.view.preview_open = preview_open;
                changed = true;
            }
        }
    }
    if changed {
        ui.changed();
    }
    s.workspace = Some(ui);
}
