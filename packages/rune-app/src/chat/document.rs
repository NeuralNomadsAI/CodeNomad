use crate::State;
use rune::El;
use rune_theme_codenomad::markdown;

mod local_images;
mod mermaid;
mod prose_view;
mod slicing;
#[cfg(test)]
mod streaming_perf_tests;
#[cfg(test)]
mod tests;
mod text_window;

pub(super) use local_images::{
    Cache as LocalImagesCache, Conversation, ToolImageShadows, tool_image_paths,
};
#[cfg(test)]
pub(super) use prose_view::prose_at;
pub(super) use prose_view::{
    bounded_prose_highlights_for, bounded_prose_matches_for, prose, prose_claimed,
    prose_pane_search, prose_search, skill_prose_matches,
};
pub(super) use slicing::{exceeds_units, prefix_only};
#[cfg(test)]
use slicing::{prefix_measured, units};
#[cfg(test)]
use text_window::measure_single_cached;
#[cfg(test)]
pub(super) use text_window::window_with_total;
pub(super) use text_window::{WindowMeasureCache, sample_bytes, window, window_with_total_stable};

pub(super) const PROSE_LIMIT: usize = 50_000;
pub(super) const TOOL_LIMIT: usize = 10_000;
pub(super) const HIGHLIGHT_LIMIT: usize = 100_000;
pub(super) const STEP: usize = 250_000;

pub(super) fn search_limit(
    query: Option<rune_theme_codenomad::timeline::search::Query<'_>>,
) -> usize {
    TOOL_LIMIT
        + if query.is_some_and(|query| query.active) {
            STEP
        } else {
            0
        }
}

pub(super) fn search_limit_for(
    s: &State,
    card_key: &str,
    query: Option<rune_theme_codenomad::timeline::search::Query<'_>>,
) -> usize {
    let revealed =
        query.is_some_and(|query| query.active) || s.transcript_display.search_revealed(card_key);
    TOOL_LIMIT + if revealed { STEP } else { 0 }
}

pub(super) fn clipped_tool_pane(
    s: &State,
    clip_key: &str,
    large: bool,
    build: impl FnOnce() -> El,
) -> El {
    let clip = s.transcript_display.tool_clock.clip_rect(clip_key);
    let nested = s.transcript_display.tool_clock.extend_clip(&clip);
    let content = s
        .transcript_display
        .tool_clock
        .with_active_clip(&nested, build);
    let watch_clip = clip.clone();
    let prev = std::cell::Cell::new(clip.get());
    markdown::tool_pane(content, large)
        .drawn_rect_into(&clip)
        .on_drawn_layout_tx(move |_: &mut State, _, tx| {
            let current = watch_clip.get();
            if current != prev.replace(current) {
                tx.wake_after(std::time::Duration::ZERO);
            }
            tx.live_only();
        })
}

pub(super) fn bounded_prose_matches(
    s: &State,
    key: &str,
    source: &str,
    limit: usize,
    conversation: Conversation<'_>,
    query: rune_theme_codenomad::timeline::search::Query<'_>,
) -> bool {
    let budget = limit.saturating_add(STEP.saturating_mul(s.transcript_display.steps(key)));
    let shown = slicing::prefix_only(source, budget);
    let truncated = shown.len() < source.len();
    let local = local_images::prepare(s, key, shown, truncated, conversation);
    let fallback = local.fallback_label();
    let image_search = local.image_search_text();
    markdown::prose_has_match_with_images(shown, truncated, query, &fallback, &image_search)
}
