mod badges;
pub(in crate::shell) use badges::format_retrying_in;
mod filter_bar;
mod focus;
mod menu;
mod projection;
mod rows;
#[cfg(test)]
mod tests;
mod view;

pub(super) const MAX_TREE_DEPTH: usize = 10;

pub(super) use focus::parse_row_focus_id;
pub(crate) use projection::is_session_row_visible as row_visible;
pub(super) use projection::{
    ProjectionCache, agent_revision, has_multiple_visible_sessions, visible_session_ids,
    visible_session_titles,
};
pub use view::view;

pub(crate) fn row_has_compact_desktop_trigger(s: &crate::State, id: &str) -> bool {
    badges::row_has_badge(s, id) || super::session_actions::is_archived(s, id)
}
