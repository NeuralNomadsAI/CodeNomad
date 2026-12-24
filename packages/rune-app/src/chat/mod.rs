pub(crate) mod actions;
pub(crate) mod anchors;
pub(crate) mod attachments;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod authentication;
pub(crate) mod connection;
#[cfg(test)]
mod content_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod cross_lot_f01_tests;
mod document;
pub(crate) mod events;
pub(crate) mod links;
mod media;
#[cfg(all(feature = "test-support", target_arch = "wasm32"))]
pub(crate) use media::browser_fixture as images_fixture;
pub(crate) use media::{Pictures, reconcile_preview, standalone};
pub(crate) mod message_actions;
pub(crate) mod queue;
pub(crate) mod reader;
pub(crate) mod reading;
mod receipts;
pub(crate) mod search_hit;
mod selection;
pub(crate) use reader::{resume, suspend};
pub(crate) mod reasoning;
#[cfg(test)]
mod rtl_tests;
pub(crate) mod session_cache;
pub(crate) mod speech;
#[cfg(test)]
mod tests;
mod tool_diff;
mod tool_groups;
mod tool_patch;
pub(crate) use tool_diff::{ComposerCaretPins, Preferences as ToolDiffPreferences};
pub(crate) mod tools;
pub(crate) mod transcript;
pub(crate) mod transport;
pub(crate) mod usage;
pub(crate) mod view;

pub(crate) fn background_session(s: &mut crate::State) {
    tools::children::Children::background_session(s);
}

pub(in crate::chat) fn active_session(s: &crate::State) -> Option<&str> {
    s.workspace.as_ref().and_then(|ui| ui.active_session())
}

pub(in crate::chat) fn input_ready(s: &crate::State) -> bool {
    s.workspace.as_ref().is_none_or(|ui| ui.input_ready())
}

pub(in crate::chat) fn mission_has_reader(s: &crate::State) -> bool {
    s.workspace
        .as_ref()
        .is_some_and(|ui| ui.mission_has_reader(s))
}

pub(in crate::chat) fn right_panel_is_status(s: &crate::State) -> bool {
    s.workspace
        .as_ref()
        .is_none_or(|ui| ui.right_panel_is_status())
}

pub(in crate::chat) fn open_session_tab_target(
    s: &crate::State,
    current: &crate::backend::Backend,
    session: &str,
) -> Option<(String, crate::backend::Backend)> {
    s.workspace
        .as_ref()
        .and_then(|ui| ui.open_session_tab_target(s, current, session))
}

pub(in crate::chat) fn capture_workspace(s: &mut crate::State) {
    let f = s.workspace_hooks.chat().capture;
    f(s);
}

pub(in crate::chat) fn mission_event(
    s: &mut crate::State,
    event: Option<&codenomad_client::transport::WorkspaceEvent>,
) {
    let f = s.workspace_hooks.chat().mission_event;
    f(s, event);
}

#[cfg(test)]
pub(crate) fn test_bind_children(s: &mut crate::State, backend: crate::backend::Backend) {
    s.transcript_display.children.bind(backend);
}
