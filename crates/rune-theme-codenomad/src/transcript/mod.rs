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
    QueuedActionIcon, arguments_button, background_button, copy_action, delete_button,
    diff_mode_button, error_dialog, fork_action, goto_session_button, icon_action, icon_toggle,
    prune_action, pruning_menu_trigger, revert_action, speak_action, wrap_button,
};
pub use messages::{
    assistant_content_card, message_block, message_card, message_header,
    message_header_with_status, queued_badge, scroll_button, scroll_controls, system_card,
};
pub use rows::{
    EMPTY_ROW_ESTIMATE_PX, RowEstimateMetrics, inline_actions_fit, message_rows,
    message_rows_with_estimates, message_rows_with_mode, quantize_row_estimate,
    queued_inline_actions_fit, row_estimate_metrics,
};
pub use sections::{
    code_block_frame, diff_frame, group_header, group_header_with_actions, io_section_header,
    io_section_label, nested_tool_header, patch_file_card,
};
pub use tool_parts::{
    TodoStatus, ToolStatus, reasoning_card, reasoning_group_parts, reasoning_header,
    technical_group, technical_group_parts, todo_empty, todo_item, todo_list, tool_card,
    tool_card_framed, tool_header, tool_status,
};
pub use typography::{
    duration_row, duration_text, part_header_text, part_header_title, reasoning_text,
    reasoning_text_style, system_text, system_text_style,
};
