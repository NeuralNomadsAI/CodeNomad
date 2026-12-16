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
pub(crate) use links::open_external;
mod media;
#[cfg(all(feature = "test-support", target_arch = "wasm32"))]
pub(crate) use media::browser_fixture as images_fixture;
pub(crate) mod message_actions;
pub(crate) mod queue;
#[cfg(feature = "test-support")]
pub(crate) use links::SAMPLE as LOOPBACK_LINK_SCENE;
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
pub(crate) use tool_groups::Groups;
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

#[cfg(test)]
pub(crate) fn test_bind_children(s: &mut crate::State, backend: crate::backend::Backend) {
    s.transcript_display.children.bind(backend);
}
