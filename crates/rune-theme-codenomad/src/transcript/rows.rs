use crate::{
    Length, TextRole,
    layout::{self, dark},
    tokens,
};
use rune::{El, col};

const INLINE_ACTIONS_MIN_WIDTH: f32 = 280.0;
const QUEUED_INLINE_ACTIONS_MIN_WIDTH: f32 = 448.0;

/// Whether the transcript lane is wide enough to show message actions inline.
pub fn inline_actions_fit(width: f32) -> bool {
    width <= 0.0 || width >= INLINE_ACTIONS_MIN_WIDTH
}

/// The queue badge and four inline actions need additional space alongside the speaker and timestamp.
pub fn queued_inline_actions_fit(width: f32) -> bool {
    width <= 0.0 || width >= QUEUED_INLINE_ACTIONS_MIN_WIDTH
}

/// Keeps Rune's default 2-viewport overscan and 1.75-viewport indexed edge while removing the
/// 32-row stick-bottom floor for confirmed tall transcripts; compact, sparse, or unknown estimates
/// delegate directly to `layout::transcript_rows` so Rune's 32-row pinned floor stays intact.
const TRANSCRIPT_OVERSCAN_VIEWPORTS: f32 = 2.0;
const TRANSCRIPT_OVERSCAN_EDGE_VIEWPORTS: f32 = 1.75;
const ESTIMATE_CARD_OVERHEAD: f32 = 56.0;
const ESTIMATE_CODE_FENCE_OVERHEAD: f32 = 44.0;
const ESTIMATE_COMPACT_ITEM: f32 = 36.0;
const ESTIMATE_CHARS_PER_LINE: usize = 88;
const ESTIMATE_ROW_CAP: f32 = 560.0;
const ESTIMATE_MAX_HEIGHT: f32 = 448.0;
const ESTIMATE_SAFETY_FACTOR: f32 = 0.80;
const ESTIMATE_BUCKET: f32 = 64.0;

#[derive(Clone, Copy, Debug)]
pub struct RowEstimateMetrics {
    pub line_height: f32,
    pub card_overhead: f32,
    pub code_fence_overhead: f32,
    pub compact_item: f32,
    pub chars_per_line: usize,
    pub row_cap: f32,
}

pub fn row_estimate_metrics() -> RowEstimateMetrics {
    RowEstimateMetrics {
        line_height: tokens(dark()).text(TextRole::Body).line_px(),
        card_overhead: ESTIMATE_CARD_OVERHEAD,
        code_fence_overhead: ESTIMATE_CODE_FENCE_OVERHEAD,
        compact_item: ESTIMATE_COMPACT_ITEM,
        chars_per_line: ESTIMATE_CHARS_PER_LINE,
        row_cap: ESTIMATE_ROW_CAP,
    }
}

/// Quantizes an average painted row height into coarse theme buckets, returning `None` when the
/// conservative estimate falls at or below the theme's `TouchTarget` baseline.
pub fn quantize_row_estimate(average_px: f32) -> Option<f32> {
    if !(average_px.is_finite() && average_px > 0.0) {
        return None;
    }
    let baseline = tokens(dark()).length(Length::TouchTarget).px();
    let scaled = average_px * ESTIMATE_SAFETY_FACTOR;
    let quantized = ((scaled / ESTIMATE_BUCKET).floor() * ESTIMATE_BUCKET).min(ESTIMATE_MAX_HEIGHT);
    (quantized > baseline).then_some(quantized)
}

/// Minimum valid per-row estimate accepted by Rune's `virtual_row_estimates` (values `<= 0.0`
/// fall back to the list's uniform estimate). Giving `1.0` pt to completed rows that paint empty
/// lets sparse filtered or locally collapsed tails resolve without exhausting Rune's retry budget
/// on compact viewports, while preserving Rune's non-clearing guarantee for measured rows.
pub const EMPTY_ROW_ESTIMATE_PX: f32 = 1.0;

#[allow(clippy::too_many_arguments)]
pub fn message_rows_with_estimates<S: 'static, V: std::hash::Hash>(
    count: usize,
    estimated_row_height: Option<f32>,
    instant: bool,
    key: impl for<'a> Fn(&'a S, usize) -> std::borrow::Cow<'a, str> + 'static,
    row_estimate: impl Fn(&S, usize) -> Option<f32> + 'static,
    estimates_version: V,
    build: impl Fn(&S, usize) -> El + 'static,
) -> El {
    message_rows_with_mode(count, estimated_row_height, instant, key, build)
        .virtual_row_estimates(row_estimate)
        .virtual_row_estimates_version(estimates_version)
}

pub fn message_rows<S: 'static>(
    count: usize,
    estimated_row_height: Option<f32>,
    key: impl for<'a> Fn(&'a S, usize) -> std::borrow::Cow<'a, str> + 'static,
    build: impl Fn(&S, usize) -> El + 'static,
) -> El {
    message_rows_with_mode(count, estimated_row_height, false, key, build)
}

pub fn message_rows_with_mode<S: 'static>(
    count: usize,
    estimated_row_height: Option<f32>,
    instant: bool,
    key: impl for<'a> Fn(&'a S, usize) -> std::borrow::Cow<'a, str> + 'static,
    build: impl Fn(&S, usize) -> El + 'static,
) -> El {
    let fallback_height = tokens(dark()).length(Length::TouchTarget).px();
    let Some(estimate) = estimated_row_height.filter(|h| h.is_finite() && *h > fallback_height)
    else {
        return layout::transcript_rows_with_mode(count, instant, key, build);
    };
    let overrides = crate::theme_context::capture_overrides();
    let rows = col()
        .w_full()
        .growth(rune::GrowthSpec::default())
        .virtual_rows(count, estimate, key, move |state, index| {
            crate::theme_context::with_captured_overrides(overrides.as_ref(), || {
                build(state, index)
            })
        })
        .virtual_overscan(
            TRANSCRIPT_OVERSCAN_VIEWPORTS,
            TRANSCRIPT_OVERSCAN_EDGE_VIEWPORTS,
        );
    if instant {
        rows.instant_changes()
    } else {
        rows
    }
}
