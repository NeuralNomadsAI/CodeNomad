use super::dark;
use crate::{kit, tokens};
use rune::{El, GrowthSpec};
use std::borrow::Cow;

/// Rune copies each emitted key before the next row. Reuse the formatting
/// buffer for a whole list rather than allocating a String for every row.
pub(crate) fn formatted_row_key<S>(
    format: impl Fn(&S, usize, &mut String),
) -> impl Fn(&S, usize, &mut dyn FnMut(&str)) {
    let buffer = std::cell::RefCell::new(String::new());
    move |state, index, emit| {
        let mut key = buffer.borrow_mut();
        key.clear();
        format(state, index, &mut key);
        emit(&key);
    }
}

/// Virtualized session sidebar rows with scroll anchoring disabled (`no_scroll_anchor`),
/// so promoting a favorite or updating a badge above the active row never scrolls
/// `session-list` down to hide the top row.
pub fn session_rows<S: 'static>(
    count: usize,
    key: impl Fn(&S, usize, &mut String) + 'static,
    build: impl Fn(&S, usize) -> El + 'static,
) -> El {
    let overrides = crate::theme_context::capture_overrides();
    rune::col()
        .w_full()
        .growth(GrowthSpec::default())
        .no_scroll_anchor()
        .instant_changes()
        .virtual_rows_key_with(
            count,
            crate::shell::notices::sidebar::DESKTOP_ROW_MIN_HEIGHT,
            formatted_row_key(key),
            move |state, index| {
                crate::theme_context::with_captured_overrides(overrides.as_ref(), || {
                    build(state, index)
                })
            },
        )
}

pub fn transcript_rows<S: 'static>(
    count: usize,
    key: impl for<'a> Fn(&'a S, usize) -> Cow<'a, str> + 'static,
    build: impl Fn(&S, usize) -> El + 'static,
) -> El {
    transcript_rows_with_mode(count, false, key, build)
}

pub(crate) fn transcript_rows_with_mode<S: 'static>(
    count: usize,
    instant: bool,
    key: impl for<'a> Fn(&'a S, usize) -> Cow<'a, str> + 'static,
    build: impl Fn(&S, usize) -> El + 'static,
) -> El {
    // Solid virtual-follow-measurements.ts uses a 40px first-row fallback;
    // the matching CSS touch-target token keeps this estimate in the shared scale.
    let overrides = crate::theme_context::capture_overrides();
    let rows = rune::col()
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            tokens(dark()).length(crate::Length::TouchTarget).px(),
            key,
            move |state, index| {
                crate::theme_context::with_captured_overrides(overrides.as_ref(), || {
                    build(state, index)
                })
            },
        );
    if instant {
        rows.instant_changes()
    } else {
        rows
    }
}

/// Overlay scrollbars surface on viewport hover or scroll. Empty track space
/// stays available to controls at the edge of the viewport.
pub(crate) fn scroll_bar_style_for(dark: bool) -> rune_kit::ScrollBarStyle {
    let t = tokens(dark);
    rune_kit::ScrollBarStyle::scroll_view(&kit(dark))
        .thumb(t.color("scrollbar-thumb"))
        .thumb_hover(t.color("scrollbar-thumb-hover"))
        .inside()
        .thumb_only()
}

pub(crate) fn scroll_bar_style() -> rune_kit::ScrollBarStyle {
    scroll_bar_style_for(dark())
}

/// Match Kit's wrapper when scrolling is switched off, retaining descendant IDs.
#[track_caller]
pub(crate) fn plain_scroll_area(viewport: El) -> El {
    let site = std::panic::Location::caller();
    let (_, _, area, viewport) =
        viewport.wrap_scroll_area((site.file(), site.line(), site.column()));
    area.child(viewport)
}

/// Wraps a vertical scroll viewport with a thin always-visible scrollbar matching Solid
/// `--scrollbar-thumb` / `--scrollbar-thumb-hover` (BA17).
#[track_caller]
pub fn thin_scroll_bar(viewport: El) -> El {
    use rune_kit::{ScrollBar, ScrollBarStyle};
    let t = tokens(dark());
    let style =
        ScrollBarStyle::native(t.color("scrollbar-thumb"), t.color("scrollbar-thumb-hover"))
            .inside()
            .always_visible();
    viewport.scroll_bar_styled(style)
}

/// 1 px vertical border separating docked panels from the conversation column (BA18).
pub fn panel_divider() -> El {
    crate::primitives::vertical_divider_with("border-base").a11y_hidden()
}
