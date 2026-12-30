//! Theme primitives for the Missions right panel, detail header, briefing card, task rows, and reader.
#[path = "../missions_editor.rs"]
mod editor;
#[path = "../missions_graph.rs"]
mod graph;
#[path = "../missions_icons.rs"]
mod icons;

mod badges;
mod chrome;
mod node_view;
mod panel;
mod reader;
mod rows;
#[cfg(test)]
mod tests;
pub mod workflow;

pub use crate::file_row_actions::icons::TRASH;
pub use crate::icons::PLUS;
pub use crate::shell::icons::{CONVERSATION, PENCIL, SETTINGS};
pub use crate::workspace_tree::icons::{CHEVRON_DOWN, CHEVRON_RIGHT, EYE, REFRESH_CW};
pub use badges::{
    ActionTone, CalloutTone, StatusTone, callout, status_badge, status_icon, unseen_task_mark,
};
pub use chrome::{
    action_bar, action_button, header_band, idle_action_bar, selection_toolbar,
    toolbar_icon_button, toolbar_menu_trigger,
};
#[cfg(test)]
use editor::playbook_chip;
pub use editor::{
    compare_verdict_card, editor_body, editor_card, editor_field_label, playbook_role_row,
    playbook_section,
};
pub use graph::{
    FIRST_LANE, LANE_MARGIN, LANE_STEP, MISSION_GRAPH_WIDTH, ROW_ANCHOR_Y, RailLane, RailVertical,
    RowRail, STUB_LANE, STUB_LEN, mirror_x, task_rail_gutter,
};
pub use icons::{
    ALERT_TRIANGLE, ARROW_DOWN, ARROW_UP, ARROW_UP_RIGHT, BOOK_OPEN, CHECK, CHECK_CIRCLE, CIRCLE,
    CIRCLE_DOT, CIRCLE_SLASH, CLOCK, COMPASS, FILE_TEXT, FLAG, HOURGLASS, LINK_2, LOCK, MAXIMIZE_2,
    MESSAGE_CIRCLE_QUESTION, MINUS, PAUSE, PAUSE_CIRCLE, PLAY, REPEAT, SCAN, SQUARE, WORKFLOW,
    X_CIRCLE, X_MARK,
};
pub use node_view::{NodePlace, node_view, reader_mode_switch, task_node};
pub use panel::{
    PastRunRow, column, inset_box, panel, panel_scroll, panel_with_overlays, past_runs_section,
    programming_section, schedule_facts, selected_detail_shell,
};
pub use reader::{
    reader_column, reader_disclosure_trigger, reader_header, reader_info_row,
    reader_open_conversation_button, reader_section_heading, reader_status_line, reader_task_link,
    reader_technical_meta,
};
pub use rows::{empty_state, mission_row_indented, task_row};
pub use rune::Icon as Glyph;

const TASK_STATUS_ICON_SIZE: f32 = 14.0;
const META_ICON_SIZE: f32 = 12.0;
const TOOLBAR_ICON_SIZE: f32 = 14.0;
const TOOLBAR_BUTTON_SIZE: f32 = 26.0;
