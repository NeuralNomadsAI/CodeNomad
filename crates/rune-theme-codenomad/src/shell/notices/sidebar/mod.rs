//! Session sidebar header, row actions, and session rename/delete dialogs aligned with Solid `session-list.tsx`.

mod badges;
mod dialogs;
mod filters;
mod row;
#[cfg(test)]
mod tests;

pub(crate) use crate::list_row::{
    DESKTOP_ROW_MIN_HEIGHT, ROW_INLINE_ACTION_TARGET as INLINE_ACTION_TARGET,
};
const MENU_ITEM_GLYPH: f32 = 14.0;

pub use crate::list_row::RowActionTone;
pub use crate::shell::dialogs::{
    DELETE_CANCEL, DELETE_CONFIRM, DELETE_DIALOG, RENAME_CANCEL, RENAME_CONFIRM, RENAME_DIALOG,
};
pub use badges::{
    ClearAction, SessionBadgeKind, dim_session_status_pill, session_archived_pill,
    session_status_pill,
};
pub use dialogs::{delete_dialog, rename_dialog};
pub use filters::{
    SelectAllState, archive_filter_select, bulk_selection_bar, filter_favorites_toggle,
    filter_footer_row, filter_reset_button, filter_scope_row, filter_select,
    filter_select_pair_widths, filter_select_row, filter_show_hidden_button, search_toggle,
    select_all_button,
};
pub use row::{
    MarkTreeRead, SessionRowSlots, compact_desktop_actions, favorite_indicator, header_center,
    infer_status_tone, inline_actions_budget, menu_favorite, overflow_trigger, row_action,
    row_expander, row_expander_spacer, row_favorite, session_row, session_row_with_tone, title,
};
