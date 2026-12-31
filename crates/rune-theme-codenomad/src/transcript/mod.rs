//! Transcript visual chrome primitives aligned with the shared CodeNomad theme.
mod actions;
mod icons;
mod messages;
mod rows;
mod sections;
pub mod selection;
#[cfg(test)]
mod tests;
mod tool_parts;
mod typography;

pub use actions::{
    QueuedActionIcon, arguments_button, arguments_menu_icon, background_button, busy_menu_trigger,
    copy_action, delete_button, diff_mode_button, error_dialog, fork_action, goto_session_button,
    part_menu, part_menu_host, prune_action, revert_action, speak_action, wrap_button,
};
pub use messages::{
    assistant_content_card, message_block, message_card, message_header,
    message_header_with_status, queued_badge, scroll_button, scroll_controls, system_card,
};
pub use rows::{
    EMPTY_ROW_ESTIMATE_PX, RowEstimateMetrics, inline_actions_fit, message_rows_with_estimates,
    quantize_row_estimate, queued_inline_actions_fit, reserve_reading_depth, row_estimate_metrics,
};
pub use sections::{
    code_block_frame, diff_frame, group_header_with_actions, io_section_label, nested_tool_header,
    patch_file_card,
};
pub(crate) use tool_parts::tool_status_width;
pub use tool_parts::{
    TodoStatus, ToolStatus, reasoning_card, reasoning_group_parts, technical_group,
    technical_group_parts, todo_empty, todo_item, todo_list, tool_card, tool_card_framed,
    tool_status, tool_status_compact,
};
pub(crate) use typography::part_header_text;
pub use typography::{
    duration_row, part_header_title, reasoning_text, reasoning_title, system_text,
};
