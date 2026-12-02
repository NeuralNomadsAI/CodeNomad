//! Theme primitives for the Missions right panel, detail header, briefing card, task rows, and reader.
#[path = "../missions_editor.rs"]
mod editor;
#[path = "../missions_graph.rs"]
mod graph;
#[path = "../missions_icons.rs"]
mod icons;

mod badges;
mod chrome;
mod panel;
mod reader;
mod rows;
#[cfg(test)]
mod tests;

pub use crate::file_row_actions::icons::TRASH;
pub use crate::git_panel::PLUS;
pub use crate::shell::icons::{CONVERSATION, MORE_HORIZONTAL, PENCIL, SETTINGS};
pub use crate::workspace_tree::icons::{CHEVRON_DOWN, CHEVRON_RIGHT, EYE, REFRESH_CW};
pub use badges::{
    ActionTone, CalloutTone, StatusTone, callout, chip, status_badge, status_icon, unseen_task_mark,
};
pub use chrome::{
    action_bar, action_button, header_band, idle_action_bar, overflow_menu, overflow_menu_item,
    search_field_height, selection_toolbar, toolbar_icon_button,
};
pub use editor::{
    compare_verdict_card, delete_confirm_card, editor_body, editor_card, editor_field_label,
    followed_source_list, hinted_textarea, playbook_chip, playbook_role_row, playbook_section,
};
pub use graph::{
    FIRST_LANE, LANE_MARGIN, LANE_STEP, MISSION_GRAPH_WIDTH, ROW_ANCHOR_Y, RailLane, RailVertical,
    RowRail, STUB_LANE, STUB_LEN, mirror_x, task_rail_gutter,
};
pub use icons::{
    ALERT_CIRCLE, ALERT_TRIANGLE, ARROW_UP_RIGHT, BOOK_OPEN, CHECK, CHECK_CIRCLE, CIRCLE,
    CIRCLE_DOT, CIRCLE_SLASH, CLOCK, COMPASS, FILE_TEXT, FLAG, HOURGLASS, LINK_2, LOCK,
    MESSAGE_CIRCLE_QUESTION, PAUSE, PAUSE_CIRCLE, PLAY, REPEAT, SQUARE, X_CIRCLE, X_MARK,
};
pub use panel::{
    briefing_card, briefing_group, column, inset_box, panel, panel_scroll, panel_with_overlay,
    past_runs_section, programming_section, schedule_facts, section_band, selected_detail_shell,
};
pub use reader::{
    reader_column, reader_disclosure_trigger, reader_header, reader_info_row,
    reader_open_conversation_button, reader_section_heading, reader_status_line, reader_task_link,
    reader_technical_meta,
};
pub use rows::{ChevronRead, empty_state, mission_row, row_chevron, task_row};
pub use rune::Icon as Glyph;

pub(super) const TASK_STATUS_ICON_SIZE: f32 = 14.0;
pub(super) const META_ICON_SIZE: f32 = 12.0;
pub(super) const TOOLBAR_ICON_SIZE: f32 = 14.0;
pub(super) const TOOLBAR_BUTTON_SIZE: f32 = 26.0;
