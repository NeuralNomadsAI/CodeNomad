//! Shared behavior-named responsive width breakpoints for the Rune application shell.

/// Narrow viewport threshold where hover-only row/header actions stay visible at rest and the
/// branded empty state uses its narrow layout (`width > 0 && width < 768`).
pub(crate) const NARROW_VIEWPORT: f32 = 768.0;

/// Transcript width threshold below or equal to which split tool diffs fall back to unified mode
/// unless explicitly overridden (`width <= 640`).
pub(crate) const COMPACT_DIFF_WIDTH: f32 = 640.0;

/// Shell viewport width threshold below which live-voice overlays and classic conversation bars
/// switch to compact controls (`width < 560`).
pub(crate) const COMPACT_VOICE_WIDTH: f32 = 560.0;

/// Shell viewport width threshold below which Completed and Running tool row statuses render
/// as icon-only badges to preserve title space (`width > 0 && width < 600`).
pub(crate) const COMPACT_TOOL_STATUS_WIDTH: f32 = 600.0;

/// Shell viewport width threshold below which the project tab strip folds its trailing action
/// buttons (Preferences, notification history, Remote Control) into an overflow menu
/// (`width > 0 && width < 640`).
pub(crate) const TAB_STRIP_ACTIONS_COLLAPSE_WIDTH: f32 = 640.0;

/// Maximum shell viewport width on portrait touch devices (phones and portrait tablets) where
/// the top project tab bar switches to a compact dropdown selector.
pub(crate) const COMPACT_PROJECT_TABS_PORTRAIT_MAX_WIDTH: f32 = 900.0;

pub(crate) fn is_narrow_viewport(width: f32) -> bool {
    width > 0.0 && width < NARROW_VIEWPORT
}

pub(crate) fn is_compact_diff_width(width: f32) -> bool {
    width <= COMPACT_DIFF_WIDTH
}

pub(crate) fn is_compact_voice_width(width: f32) -> bool {
    width < COMPACT_VOICE_WIDTH
}

pub(crate) fn is_compact_tool_status_width(width: f32) -> bool {
    width > 0.0 && width < COMPACT_TOOL_STATUS_WIDTH
}

pub(crate) fn tab_strip_actions_collapsed(width: f32) -> bool {
    width > 0.0 && width < TAB_STRIP_ACTIONS_COLLAPSE_WIDTH
}

pub(crate) fn compact_project_tabs(width: f32, touch: bool, portrait: bool) -> bool {
    is_narrow_viewport(width)
        || (touch && portrait && width > 0.0 && width <= COMPACT_PROJECT_TABS_PORTRAIT_MAX_WIDTH)
}
