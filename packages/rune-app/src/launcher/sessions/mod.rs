//! Session listing, selection, attachment, and lifecycle coordination for the launcher.
mod bind;
mod lifecycle;
mod listing;
mod select;
#[cfg(test)]
mod tests;
mod tree;
mod unanswered;

#[cfg(target_arch = "wasm32")]
pub(super) use bind::attach;
pub(crate) use bind::{bind, bind_restored, bind_search};
pub(super) use bind::{bind_created, bind_selected};
#[cfg(feature = "test-support")]
pub use lifecycle::back;
#[cfg(test)]
pub(super) use lifecycle::can_rebind;
pub(super) use lifecycle::retire_session;
pub use lifecycle::{
    can_change_session, can_open_child_session, close_session, create, create_blank,
};
pub(crate) use lifecycle::{can_close_session, clear_conversation_only};
pub use listing::list;
pub(super) use listing::protected_session_ids;
pub use select::{can_visit, choose, reload_session, visit};
pub(crate) use select::{
    choose_after, choose_child_ticket, choose_destination, choose_mission_conversation,
};
pub(super) use select::{
    dismiss_origin_panel, retry_cold_selection, reveal_mission_question, select_again,
};
pub(super) use unanswered::{await_answer, poll_awaited};
