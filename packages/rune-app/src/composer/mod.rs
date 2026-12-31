//! Session composer view and input ownership.
mod actions;
pub(crate) mod agents_refresh;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod aside_and_focus_tests;
mod auto_session;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod auto_session_tests;
pub(crate) mod btw;
#[cfg(test)]
mod chrome_tests;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod clipboard;
pub(crate) mod command_receipts;
pub(crate) mod device;
pub(crate) mod device_picker;
pub(crate) mod draft;
mod draft_media;
pub(crate) mod draft_storage;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod gesture_tests;
mod line_snapshot;
pub(crate) mod literal;
pub(crate) mod live_voice;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod live_voice_tests;
mod long_paste;
pub(crate) mod menu;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod mock_http;
mod model_picker;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod p95_composer_tests;
#[cfg(test)]
mod parity_batch3_tests;
mod picker;
pub(crate) mod pre_session;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod pre_session_tests;
pub(crate) mod recall;
mod selectors;
#[cfg(test)]
mod shell_mode_tests;
mod shortcuts;
pub(crate) use shortcuts::{confirm_escape_abort, is_session_busy};
#[cfg(test)]
mod shortcuts_tests;
pub(crate) mod slash_builtin;
pub(crate) mod speech;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod speech_tests;
mod tokens;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod typing_perf_tests;
pub(crate) mod view;
#[cfg(any(target_arch = "wasm32", test))]
mod web_bang;
#[cfg(any(test, all(not(target_arch = "wasm32"), feature = "test-support")))]
pub(crate) use actions::command_held;
pub(crate) use actions::recover_draft::poll as poll_draft_check;
pub(crate) use actions::{
    Owner, UnconfirmedPrompt, acknowledge, can_send, cancel_queued_input, clear_undo_prefill,
    confirm_shell, confirmed_rows, current_session_instructions, interrupt, poll_queued_input,
    record_undo_prefill, send, settle_pending,
};
#[cfg(test)]
pub(crate) use actions::{observe_shell, reconcile};
pub(crate) use auto_session::{
    AutoSession, cancel as cancel_auto_session, poll as poll_auto_session,
};

pub(in crate::composer) fn can_insert_text(s: &crate::State) -> bool {
    !s.screen.is_launcher()
        && !s.composer.shell_mode
        && !s.composer_editing_locked()
        && !s.draft.is_composing()
}

pub(in crate::composer) fn capture_workspace(s: &mut crate::State) {
    let f = s.workspace_hooks.composer().capture;
    f(s);
}

pub(in crate::composer) fn draft_changed(s: &mut crate::State, tx: &mut rune::Tx) {
    if s.composer.shell_mode {
        s.composer.picker.reset();
    } else {
        s.composer
            .picker
            .draft_updated(&s.draft, &s.composer.draft, &s.reads, &s.wake);
    }
    let f = s.workspace_hooks.composer().draft_changed;
    f(s, tx);
}

pub(in crate::composer) fn attachment_draft_admissible(s: &crate::State) -> bool {
    (s.workspace_hooks.composer().attachment_draft_admissible)(s)
}

pub(in crate::composer) fn has_unconfirmed(s: &crate::State) -> bool {
    s.workspace.as_ref().is_some_and(|ui| ui.has_unconfirmed())
}

pub(in crate::composer) fn prompt_receipts_full(s: &crate::State) -> bool {
    s.workspace
        .as_ref()
        .is_some_and(|ui| ui.prompt_receipts_full(s))
}
