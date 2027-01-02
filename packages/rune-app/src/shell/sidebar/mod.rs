mod badges;
pub(in crate::shell) use badges::{format_retrying_in, retry_duration};
mod filter_bar;
mod focus;
mod menu;
mod projection;
mod rows;
#[cfg(test)]
mod tests;
mod view;

pub(super) const MAX_TREE_DEPTH: usize = crate::launcher::Launcher::MAX_TREE_DEPTH;

pub(super) use focus::parse_row_focus_id;
pub(crate) use projection::is_session_row_visible as row_visible;
pub(super) use projection::{
    ProjectionCache, agent_revision, has_multiple_visible_sessions, visible_session_ids,
    visible_session_titles,
};
#[cfg(test)]
pub(crate) fn visible_session_ids_for_test(s: &crate::State) -> Vec<String> {
    visible_session_ids(s)
}
pub use view::view;

pub(super) fn row_uses_compact_desktop_trigger(
    width: f32,
    title: &str,
    depth: usize,
    has_checkbox: bool,
    has_expander: bool,
    has_badge_or_archived: bool,
) -> bool {
    has_badge_or_archived
        || rune_theme_codenomad::shell::notices::sidebar::compact_desktop_actions(
            width,
            title,
            depth,
            has_checkbox,
            has_expander,
        )
}

pub(super) fn row_has_compact_desktop_trigger(s: &crate::State, id: &str) -> bool {
    if badges::row_has_badge(s, id) || super::session_actions::is_archived(s, id) {
        return true;
    }
    let Some(l) = s.screen.launcher() else {
        return false;
    };
    let (rows, _) = projection::visible_rows(s, l);
    let Some(entry) = rows.iter().find(|row| row.id == id) else {
        return false;
    };
    let title = if entry.title.is_empty() {
        crate::strings::t("sessionList.session.untitled")
    } else {
        entry.title.as_str()
    };
    let any_has_children = rows.iter().any(|row| row.has_children);
    row_uses_compact_desktop_trigger(
        s.shell.panel_width(0),
        title,
        entry.depth,
        l.show_search,
        entry.has_children || any_has_children,
        false,
    )
}
