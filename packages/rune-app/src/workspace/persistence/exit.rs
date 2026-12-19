pub(crate) fn finish(s: &mut crate::State, _: &mut rune::Tx) {
    super::super::state::settle_prompt_receipts_for_finish(s);
    super::super::capture_files_mode(s);
    super::super::capture(s);
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    crate::settings::startup_state::wait_for_flight(s, std::time::Duration::from_secs(5));
    if let Some(mut ui) = s.workspace.take() {
        ui.openings.close();
        let stashed = s.temporary.stashed_for_snapshot();
        let snapshot = ui.snapshot_with_stashed(stashed);
        #[cfg(not(target_arch = "wasm32"))]
        ui.persistence.flush_panel_widths(snapshot.panel_widths);
        ui.persistence.flush_preview_history(&s.preview);
        let drafts_saved = ui.persistence.flush_file_drafts(&s.documents);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let drafts_persisted = ui.persistence.restore_enabled && drafts_saved;
            crate::files::document::recovery::show(
                s.documents.closing_drafts(!drafts_persisted),
                !drafts_saved,
            );
        }
        if ui.persistence.flush(&snapshot) && drafts_saved && !ui.has_unsaved_large_drafts() {
            ui.release_all_with_stashed(stashed);
        } else {
            #[cfg(target_arch = "wasm32")]
            if let Some(store) = &ui.persistence.store {
                store.retain_on_exit();
            }
            crate::platform::release_records_on_exit(Vec::new(), ui.openings.clone());
        }
        s.workspace = Some(ui);
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn release_window_store(s: &mut crate::State) {
    if let Some(ui) = s.workspace.as_mut() {
        ui.persistence.store = None;
    }
}
