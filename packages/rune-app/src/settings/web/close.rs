use super::super::{Preferences, responsive::Section};
#[cfg(target_arch = "wasm32")]
use super::PermissionRequest;
use super::{AfterPaletteSave, Panel};
use crate::State;

pub(super) fn close(s: &mut State) {
    let panel = &mut s.settings.web;
    if panel.config_files.busy() || panel.memory_editor.busy() {
        return;
    }
    if panel.general.dismiss_overlay() {
        return;
    }
    let mut prefs = s.settings.shared.borrow_mut();
    request_close_panel(panel, &mut prefs);
}

pub(in crate::settings) fn close_for_navigation(s: &mut State) {
    let panel = &mut s.settings.web;
    if panel.config_files.busy() || panel.memory_editor.busy() {
        return;
    }
    let _ = panel.general.dismiss_overlay();
    let mut prefs = s.settings.shared.borrow_mut();
    request_close_panel(panel, &mut prefs);
}

pub(in crate::settings) fn finish_server_open(s: &mut State) {
    close(s);
}

pub(super) fn request_close_panel(panel: &mut Panel, prefs: &mut Preferences) {
    panel.deferred_open = None;
    if panel.config_files.busy()
        || panel.memory_editor.busy()
        || panel.sidecars.busy()
        || prefs.memory_entry_writing()
    {
        panel.sync_general_memory(prefs);
        return;
    }
    panel.general.settle_save(prefs);
    if panel.general.busy(prefs) {
        panel.after_palette_save = Some((prefs.binding_epoch(), AfterPaletteSave::Close));
        return;
    }
    if panel.config_files.dirty() {
        panel.confirm_config_close = true;
        return;
    }
    if panel.general.dirty() {
        panel.confirm_palette_close = true;
        return;
    }
    if panel.memory_editor.has_unsaved() {
        panel.confirm_memory_close = true;
        return;
    }
    panel.catalog.prepare_visibility_close(prefs);
    #[cfg(target_arch = "wasm32")]
    if prefs
        .closing_visibility
        .as_ref()
        .is_some_and(|vis| vis.has_unresolved_write())
    {
        panel.closing_visibility = prefs.visibility_draining();
        panel.save_warning = !panel.closing_visibility;
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if panel.save_warning {
        panel.save_warning = false;
        prefs.acknowledge_memory_write_failure();
        panel.config_files.acknowledge_unconfirmed_write();
        prefs.acknowledge_sidecar_writes();
        close_panel(panel, prefs);
        return;
    } else if panel.closing_drain.is_some() {
        // Repeated Close/Back while settling is idempotent; wait for the bounded drain.
        return;
    } else if let Some(drain) = prefs.begin_close_drain(prefs.main_wake.clone()) {
        panel.info.close();
        panel.narrow.close_picker();
        panel.closing_drain = Some(drain);
        return;
    } else if prefs.has_unconfirmed_writes()
        || prefs.sidecar_warning_pending()
        || panel.config_files.has_unconfirmed_write()
    {
        panel.info.close();
        panel.save_warning = true;
        return;
    }
    close_panel(panel, prefs);
}

#[cfg(target_arch = "wasm32")]
pub(super) fn can_retry_visibility(prefs: &Preferences) -> bool {
    prefs.can_retry()
        && prefs
            .closing_visibility
            .as_ref()
            .is_some_and(|vis| vis.can_retry_close(prefs.provider_target.as_ref()))
}

#[cfg(target_arch = "wasm32")]
pub(super) fn retry_visibility_close(s: &mut State) {
    let mut prefs = s.settings.shared.borrow_mut();
    if can_retry_visibility(&prefs)
        && let Some(vis) = prefs.closing_visibility.as_mut()
    {
        vis.retry_close();
        request_close_panel(&mut s.settings.web, &mut prefs);
    }
}

pub(super) fn acknowledge_save_warning(s: &mut State) {
    let panel = &mut s.settings.web;
    let mut prefs = s.settings.shared.borrow_mut();
    #[cfg(not(target_arch = "wasm32"))]
    {
        prefs.acknowledge_memory_write_failure();
        panel.config_files.acknowledge_unconfirmed_write();
        prefs.acknowledge_sidecar_writes();
    }
    close_panel(panel, &mut prefs);
}

pub(super) fn close_panel(panel: &mut Panel, prefs: &mut Preferences) {
    panel.shown = false;
    panel.narrow.close_picker();
    panel.deferred_open = None;
    panel.memory_deferred = false;
    panel.confirm_config_close = false;
    panel.confirm_palette_close = false;
    panel.confirm_memory_close = false;
    panel.save_warning = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        panel.closing_drain = None;
    }
    panel.pending_section = None;
    panel.after_palette_save = None;
    prefs.set_palette_preview(None);
    panel.general.close();
    panel.advanced_help = None;
    panel.notification_info = None;
    panel.notification_sweep = Default::default();
    panel.behavior.close();
    panel.catalog.suspend();
    prefs.closing_visibility = None;
    #[cfg(target_arch = "wasm32")]
    {
        panel.closing_visibility = false;
    }
    panel.servers.close();
    panel.sidecars.close();
    prefs.show_sidecars(false);
    panel.stats.suspend();
    prefs.hide_opencode();
    prefs.show_environment(false);
    prefs.show_speech(false);
    panel.environment = Default::default();
    panel.logging.close();
    panel.remote.close();
    panel.info.close();
    panel.missions.close();
    panel.speech.close();
    panel.server_settings = Default::default();
    prefs.leave_destinations();
    panel.recording_shortcut = false;
    panel.shortcut_capture = Default::default();
    #[cfg(target_arch = "wasm32")]
    if panel.notification_permission.get() != PermissionRequest::Pending {
        panel.notification_permission.set(PermissionRequest::Idle);
    }
    panel.opencode.suspend();
    panel.scope = Default::default();
    panel.config_files = Default::default();
    if matches!(
        panel.section,
        Section::OpenCode | Section::Remote | Section::Servers | Section::ConfigFiles
    ) {
        panel.section = Section::General;
    }
    prefs.provider_target = None;
    prefs.memory.show(false);
    panel.memory_editor.close();
    panel.memory_help.clear();
}

fn dismiss_inline_overlay(s: &mut State, mut tx: Option<&mut rune::Tx>) -> bool {
    let panel = &mut s.settings.web;
    if panel.is_closing() {
        return true;
    }
    if let Some(tx) = tx.as_deref_mut()
        && panel.narrow.close_picker_focus(tx)
    {
        return true;
    }
    if panel.narrow.close_picker() {
        return true;
    }
    if panel.confirm_config_close {
        panel.confirm_config_close = false;
        panel.sync_general_memory(&mut s.settings.shared.borrow_mut());
        return true;
    }
    if panel.confirm_palette_close {
        panel.confirm_palette_close = false;
        panel.sync_general_memory(&mut s.settings.shared.borrow_mut());
        return true;
    }
    if panel.confirm_memory_close {
        panel.confirm_memory_close = false;
        panel.sync_general_memory(&mut s.settings.shared.borrow_mut());
        return true;
    }
    if panel.save_warning {
        acknowledge_save_warning(s);
        return true;
    }
    if panel.pending_section.take().is_some() {
        panel.sync_general_memory(&mut s.settings.shared.borrow_mut());
        return true;
    }
    if panel.general.dismiss_overlay() {
        return true;
    }
    if matches!(
        panel.section,
        Section::General
            | Section::Advanced
            | Section::Voice
            | Section::Providers
            | Section::Missions
    ) && panel.server_settings.dismiss_picker()
    {
        return true;
    }
    if panel.section == Section::OpenCode && panel.opencode.dismiss_overlays() {
        return true;
    }
    if panel.section == Section::SideCars && panel.sidecars.dismiss_picker() {
        return true;
    }
    if panel.section == Section::Info && panel.info.dismiss_picker() {
        return true;
    }
    if matches!(panel.section, Section::Remote | Section::Conversation)
        && panel.remote.dismiss_picker()
    {
        return true;
    }
    // A dialog closes before the key entry it hides.
    if panel.section == Section::Providers && panel.speech.sound.dismiss_modal() {
        return true;
    }
    if let Some(tx) = tx
        && panel.section == Section::Providers
        && (panel.catalog.dismiss_modal(tx) || panel.catalog.cancel_websearch_key())
    {
        return true;
    }
    if panel.memory_editor.shown() {
        panel.memory_editor.dismiss();
        return true;
    }
    if panel.section == Section::General && s.settings.shared.borrow_mut().dismiss_memory_overlay()
    {
        return true;
    }
    if panel.section == Section::Missions && panel.missions.cancel_confirm() {
        return true;
    }
    if panel.section == Section::Servers && panel.servers.dismiss_overlay() {
        return true;
    }
    if panel.section == Section::Voice && panel.speech.cancel_overlays() {
        return true;
    }
    s.settings
        .shared
        .borrow_mut()
        .cancel_memory_cleanup_confirmation()
}

pub(super) fn handle_escape(s: &mut State, tx: &mut rune::Tx) {
    if dismiss_inline_overlay(s, Some(tx)) {
        return;
    }
    close(s);
}

pub(super) fn close_or_dismiss_overlay(s: &mut State) {
    if dismiss_inline_overlay(s, None) {
        return;
    }
    close(s);
}

#[cfg(all(test, not(any(target_arch = "wasm32", mobile))))]
#[test]
fn audit_prefs_inline_close_settles_second_visibility_edit_without_reopening() {
    use crate::{files::test_http::Http, platform};
    use std::{sync::Arc, time::Duration};

    platform::block_on(async {
        let host = Http::new().await;
        let mut prefs = Preferences::default();
        prefs.fixture();
        prefs.backend = Some(host.backend.clone());
        let mut panel = Panel {
            shown: true,
            section: Section::Providers,
            ..Panel::default()
        };
        let received = panel.catalog.audit_prefs_queue_visibility(&mut prefs).await;
        request_close_panel(&mut panel, &mut prefs);
        let wake: rune::Waker = Arc::new(|| {});
        let mut tx = rune::Tx::default();
        let patch = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                panel.poll(&mut prefs, &wake, true);
                panel.poll_stats(&mut prefs, &wake, true, 0.0, &mut tx);
                if !panel.shown()
                    && let Ok(patch) = received.try_recv()
                {
                    break patch;
                }
                platform::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("inline close lost the second edit");
        assert_eq!(
            patch["settings"]["modelVisibility"]["demo"]["hiddenModelIds"],
            serde_json::json!(["A", "B"])
        );
        assert!(prefs.provider_target.is_none());
        assert!(!panel.save_warning);
    });
}
