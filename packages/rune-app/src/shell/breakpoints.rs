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

pub(crate) fn is_narrow_viewport(width: f32) -> bool {
    width > 0.0 && width < NARROW_VIEWPORT
}

pub(crate) fn is_compact_diff_width(width: f32) -> bool {
    width <= COMPACT_DIFF_WIDTH
}

pub(crate) fn is_compact_voice_width(width: f32) -> bool {
    width < COMPACT_VOICE_WIDTH
}
