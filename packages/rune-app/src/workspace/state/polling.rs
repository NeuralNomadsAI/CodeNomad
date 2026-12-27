//! Workspace persistence, background tabs and active-panel updates.
#[cfg(target_arch = "wasm32")]
use super::platform;
use super::{
    State, Tab, Tx, background_restore, blank_cleanup, catalogue, idle_markers,
    observation::poll_cached, panel_state, resume,
};
use codenomad_client::transport::WorkspaceEvent;

pub(crate) fn event_workspace_id(event: &WorkspaceEvent) -> Option<&str> {
    match event {
        WorkspaceEvent::NativeFilesystemChanged { workspace_id }
        | WorkspaceEvent::FilesChanged { workspace_id, .. }
        | WorkspaceEvent::WorktreesChanged { workspace_id }
        | WorkspaceEvent::SessionMoved { workspace_id, .. }
        | WorkspaceEvent::SessionGoalChanged { workspace_id, .. }
        | WorkspaceEvent::ServicesConfigChanged { workspace_id }
        | WorkspaceEvent::ShellExited { workspace_id }
        | WorkspaceEvent::SessionJobsChanged { workspace_id, .. }
        | WorkspaceEvent::IntegrationsChanged { workspace_id, .. }
        | WorkspaceEvent::NativeStreamStatus { workspace_id, .. }
        | WorkspaceEvent::Stopped { workspace_id, .. } => Some(workspace_id.as_str()),
        WorkspaceEvent::PluginsChanged { workspace_id, .. }
        | WorkspaceEvent::McpStatusChanged { workspace_id } => workspace_id.as_deref(),
        _ => None,
    }
}

pub(in crate::workspace) fn settle_prompt_receipts_for_finish(s: &mut State) {
    let Some(ui) = s.workspace.as_ref() else {
        return;
    };
    let active = ui.active;
    let tabs = ui.entries.len();
    crate::chat::events::drain_outgoing_incoming_deleted(s);
    crate::composer::settle_pending(s, crate::transport::PromptOutcome::Unconfirmed);
    for index in 0..tabs {
        if index != active {
            super::observation::drain_inactive_for_close(s, index);
        }
    }
    if let Some(mut ui) = s.workspace.take() {
        super::drafts::poll_outgoing_prompts(s, &mut ui);
        s.workspace = Some(ui);
    }
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
impl super::Ui {
    fn update_profile_policy(
        &mut self,
        s: &mut State,
        exit_wait: Option<std::time::Duration>,
    ) -> (bool, Option<bool>) {
        let mut changed = self.persistence.poll_profile_policy(
            self.revision,
            &s.documents,
            &mut s.saved_outlines,
            s.wake.clone(),
            exit_wait,
        );
        let cleared = self.persistence.take_cleared_transcripts();
        if cleared.is_some() {
            self.forget_transcript_cache();
        }
        if self.persistence.take_cleared_preview_history() {
            s.preview.discard_saved_histories();
            self.mark_preview_history_cleared();
        }
        if self.persistence.take_reactivated() {
            s.preview.mark_history_dirty_if_nonempty();
            self.changed();
        }
        // On exit, only a reset already started by this window has a baseline for its edits.
        if exit_wait.is_none() {
            changed |= self.persistence.start_profile_policy(
                self.revision,
                s.preview.history_revision(),
                &s.documents,
                &mut s.saved_outlines,
                s.wake.clone(),
            );
        }
        (changed, cleared)
    }

    pub(crate) fn wait_for_profile_reset(s: &mut State, timeout: std::time::Duration) {
        let Some(mut ui) = s.workspace.take() else {
            return;
        };
        let (_, cleared) = ui.update_profile_policy(s, Some(timeout));
        s.workspace = Some(ui);
        if let Some(erased) = cleared {
            crate::chat::session_cache::forget_saved(s, erased);
        }
    }
}

pub fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let Some(mut ui) = s.workspace.take() else {
        return false;
    };
    crate::settings::suspend_workspace_picture_unbinds(s);
    ui.clock = now;
    let loading = ui.persistence.loading;
    let mut changed = s.command_receipts.poll_closed_shells();
    if let Some((saved, restored_widths, drafts)) = ui.persistence.poll_load() {
        ui.persistence.file_draft_read_error = match drafts {
            Ok(Some(bytes)) => !s.documents.hydrate_file_drafts(&bytes),
            Ok(None) => false,
            Err(_) => true,
        };
        s.documents
            .block_file_draft_updates(ui.persistence.file_draft_read_error);
        if let Some(saved) = saved {
            ui.hydrate(saved);
            s.shell.file_wrap = ui.file_wrap.unwrap_or(false);
        }
        if let Some(entries) = ui.persistence.take_loaded_preview_history() {
            s.preview.hydrate_decoded_history(entries);
        }
        let widths = super::super::panel_layout::merge_widths(restored_widths, ui.panel_widths);
        ui.panel_widths = widths;
        changed |= s.shell.restore_widths(widths);
    }
    #[cfg(not(target_arch = "wasm32"))]
    let booting = s.screen.launcher().is_some_and(|l| l.booting());
    #[cfg(target_arch = "wasm32")]
    let booting = false;
    let became_ready = loading && !ui.persistence.loading;
    if became_ready && !booting {
        ui.ready = true;
        #[cfg(target_arch = "wasm32")]
        {
            if let Some(wrap) = platform::storage::browser_file_wrap() {
                s.shell.file_wrap = wrap;
            }
            let browser_widths = super::super::panel_layout::load_browser();
            let widths = super::super::panel_layout::merge_widths(browser_widths, ui.panel_widths);
            ui.panel_widths = widths;
            changed |= s.shell.restore_widths(widths);
        }
    }
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    let cleared_transcripts = {
        let (updated, cleared) = ui.update_profile_policy(s, None);
        changed |= updated;
        cleared
    };
    ui.persistence.poll_panel_widths(s.wake.clone());
    changed |= ui.persistence.poll_file_draft_retry(&s.documents);
    #[cfg(target_arch = "wasm32")]
    platform::pairing::set_defer_checks(s, true);
    ui.background_watches.sync(&ui.entries, s);
    let (cached_changed, deleted_by_tab) = poll_cached(s, &mut ui, Some(now), tx);
    changed |= cached_changed;
    changed |= super::drafts::poll_outgoing_prompts(s, &mut ui);
    changed |= blank_cleanup::poll(s, &mut ui, tx);
    changed |= background_restore::poll(s, &mut ui, tx);
    changed |= idle_markers::poll(s, &mut ui, now, tx);
    let (missions_changed, mission_auth_expired) = panel_state::poll_missions(&mut ui, s, tx);
    changed |= missions_changed;
    let stashed = s.temporary.stashed_for_snapshot();
    ui.stage_with_stashed(stashed);
    let previous_error = (
        ui.persistence.read_error,
        ui.persistence.write_error,
        ui.persistence.partial,
        ui.persistence.draft_blobs_failed,
    );
    if ui.persistence.poll_save_ready(ui.revision, now, tx) {
        let snapshot = ui.snapshot_with_stashed(stashed);
        ui.persistence.start_save(&snapshot, s.wake.clone());
    }
    ui.persistence
        .poll_preview_history(&s.preview, now, tx, s.wake.clone());
    let error = (
        ui.persistence.read_error,
        ui.persistence.write_error,
        ui.persistence.partial,
        ui.persistence.draft_blobs_failed,
    );
    s.workspace = Some(ui);
    changed |= crate::settings::resume_workspace_picture_unbinds(s);
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    if let Some(erased) = cleared_transcripts {
        crate::chat::session_cache::forget_saved(s, erased);
    }
    panel_state::follow_mission_conversation(s, tx);
    changed |= panel_state::drain_mission_goal_errors(s);
    #[cfg(target_arch = "wasm32")]
    platform::pairing::flush_deferred_checks(s);
    if !mission_auth_expired.is_empty() {
        #[cfg(not(target_arch = "wasm32"))]
        for expired in mission_auth_expired {
            changed |= crate::settings::authentication_required(s, &expired);
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = mission_auth_expired;
            crate::platform::pairing::observe(s);
        }
    }
    changed |= catalogue::poll(s, now, tx);
    changed |= idle_markers::refresh_idle_presentation(s, now, tx);
    for (index, id) in deleted_by_tab {
        changed |= super::drafts::recover_missing_session_draft_in(s, Some(index), &id);
    }
    changed |= super::drafts::drain_window_deleted_sessions(s);
    changed |= super::drafts::poll_restored_draft_checks(s);
    changed |= super::drafts::poll_pending_deleted(s);
    if became_ready {
        resume(s, tx);
    }
    changed |= super::tabs::poll_sidecar_activation(s, tx);
    let is_launcher = s.screen.is_launcher();
    let pending_preview = if !is_launcher
        && let Some(ui) = s.workspace.as_mut()
        && let Some(entry) = ui.entries.get_mut(ui.active)
        && entry.restore_preview
    {
        match &entry.saved {
            Tab::Workspace(saved) => match saved.active_session_id.as_deref() {
                Some(expected)
                    if entry
                        .binding
                        .as_ref()
                        .is_some_and(|binding| binding.session == expected) =>
                {
                    entry.restore_preview = false;
                    Some((expected.to_owned(), entry.key.clone()))
                }
                Some(_) => None,
                None => {
                    entry.restore_preview = false;
                    None
                }
            },
            Tab::Blank | Tab::SideCar(_) => {
                entry.restore_preview = false;
                None
            }
        }
    } else {
        None
    };
    if let Some((session_id, tab_key)) = pending_preview {
        crate::preview::open_session_preview(s, &session_id, &tab_key, None, tx);
        changed = true;
    }
    changed || became_ready || error != previous_error
}
pub fn poll_file_drafts(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let Some(mut ui) = s.workspace.take() else {
        return false;
    };
    let previous_error = ui.persistence.file_draft_error;
    ui.persistence
        .poll_file_drafts(&s.documents, now, tx, s.wake.clone());
    let changed = ui.persistence.file_draft_error != previous_error;
    s.workspace = Some(ui);
    changed
}
pub fn file_draft_status(s: &State) -> Option<&'static str> {
    let ui = s.workspace.as_ref()?;
    (ui.persistence.file_draft_error
        || ui.persistence.file_draft_read_error
        || s.documents.has_unretained_file_drafts())
    .then_some("filesPanel.draftLimit")
}

pub fn status(s: &State) -> Option<&'static str> {
    let ui = s.workspace.as_ref()?;
    if ui.persistence.read_error {
        Some("rune.restore_error")
    } else if ui.persistence.write_error
        || ui.persistence.partial
        || ui.persistence.draft_blobs_failed
        || ui.has_unsaved_large_drafts()
    {
        Some("rune.save_error")
    } else {
        file_draft_status(s)
    }
}

#[cfg(test)]
mod tests {
    use super::{file_draft_status, status};
    use crate::workspace::Ui;

    #[test]
    fn file_draft_error_stays_visible_alongside_workspace_restore_error() {
        let mut s = crate::init();
        let mut ui = Ui::new();
        ui.persistence.read_error = true;
        ui.persistence.file_draft_error = true;
        s.workspace = Some(ui);
        assert_eq!(status(&s), Some("rune.restore_error"));
        assert_eq!(file_draft_status(&s), Some("filesPanel.draftLimit"));
        let mut rt = rune::Runtime::new(
            s,
            |s, cx| crate::shell::view(s, cx, |_, _| rune::el()),
            (1000.0, 600.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let alerts: Vec<_> = rt
            .elements()
            .iter()
            .filter(|e| e.role == "alert")
            .filter_map(|e| e.text.clone())
            .collect();
        assert_eq!(alerts.len(), 2);
        assert!(
            alerts
                .iter()
                .any(|l| l == crate::strings::t("rune.restore_error"))
        );
        assert!(
            alerts
                .iter()
                .any(|l| l == crate::strings::t("filesPanel.draftLimit"))
        );
        // At narrow mobile widths, French alert text wraps within the viewport instead of clipping.
        rt.set_viewport((320.0, 600.0), 1.0);
        crate::strings::with_locale("fr", || {
            rt.frame(0.02);
        });
        let narrow_alerts: Vec<_> = rt
            .elements()
            .into_iter()
            .filter(|e| e.role == "alert")
            .collect();
        assert_eq!(narrow_alerts.len(), 2);
        for node in &narrow_alerts {
            assert!(
                node.rect[0] + node.rect[2] <= 320.5,
                "alert overflowed 320px viewport: {node:?}"
            );
        }
        rt.state.workspace.as_mut().unwrap().persistence.read_error = false;
        rt.set_viewport((1000.0, 600.0), 1.0);
        rt.frame(0.02);
        let alerts: Vec<_> = rt
            .elements()
            .iter()
            .filter(|e| e.role == "alert")
            .filter_map(|e| e.text.clone())
            .collect();
        assert_eq!(alerts, vec![crate::strings::t("filesPanel.draftLimit")]);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn post_files_poll_schedules_file_draft_wake_in_same_frame() {
        let parent = std::env::temp_dir().join(codenomad_client::http::client_id().unwrap());
        std::fs::create_dir(&parent).unwrap();
        let store =
            crate::platform::block_on(crate::platform::storage::Store::open(parent.join("rune")))
                .unwrap();
        let mut s = crate::init();
        let mut ui = Ui::new();
        ui.ready = true;
        ui.persistence.store = Some(store.clone());
        s.workspace = Some(ui);
        let mut rt = rune::Runtime::new(
            s,
            |_, _| rune::el(),
            (100.0, 100.0),
            rune::Env::new(false, 1.0),
        );
        rt.poll = Some(crate::poll);
        rt.frame(1.0);
        assert!(rt.wake_deadline().is_none());
        rt.state
            .documents
            .insert_test_file_draft("src/lib.rs", "edited");
        rt.frame(0.02);
        let due = rt
            .wake_deadline()
            .expect("crate::poll must arm tx.wake_at for pending file drafts");
        assert!(due > rt.clock);
        let step = (due - rt.clock).max(0.0) + 0.01;
        rt.frame(step);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while store.file_draft_write_count() == 0 {
            assert!(std::time::Instant::now() < deadline);
            rt.frame(0.02);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        drop(rt);
        while store.file_draft_worker_running() || store.files_refcount() > 1 {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let persisted = crate::platform::block_on(store.load_file_drafts())
            .unwrap()
            .unwrap();
        assert!(String::from_utf8_lossy(&persisted).contains("edited"));
        drop(store);
        std::fs::remove_dir_all(parent).unwrap();
    }
}
