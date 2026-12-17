use crate::{
    Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{Cx, El, ScrollSpec};

const DEFAULT_COMPOSER_MIN: f32 = 104.0;
const MIN_COMPOSER_HEIGHT: f32 = 44.0;
const MIN_COMPOSER_HEIGHT_RATIO: f32 = 0.08;
const MAX_COMPOSER_HEIGHT_RATIO: f32 = 0.60;
const MAX_COMPOSER_HEIGHT: f32 = 320.0;
const TRANSCRIPT_RESERVE: f32 = 64.0;

/// Returns `(min_height, max_height)` bounds in points for the composer at `viewport` height.
pub fn composer_height_bounds(viewport: f32) -> (f32, f32) {
    let min_h = composer_minimum_for_viewport(viewport);
    let max_h = finite_positive(viewport)
        .map_or(MAX_COMPOSER_HEIGHT, |h| {
            (h * MAX_COMPOSER_HEIGHT_RATIO).floor()
        })
        .max(min_h);
    (min_h, max_h)
}

pub fn clamp_composer_height(height: f32, viewport: f32) -> (f32, f32) {
    let (min_h, max_h) = composer_height_bounds(viewport);
    (height.clamp(min_h, max_h), max_h)
}

/// Converts a clamped composer height in points into a bounded viewport height ratio.
pub fn composer_height_ratio(height: f32, viewport: f32) -> f32 {
    let safe_viewport = finite_positive(viewport).unwrap_or(MAX_COMPOSER_HEIGHT);
    (height / safe_viewport).clamp(MIN_COMPOSER_HEIGHT_RATIO, MAX_COMPOSER_HEIGHT_RATIO)
}

/// Resolves the baseline composer height in points from its last measured box when no custom
/// height ratio is set.
pub fn default_composer_height(measured: f32, viewport: f32) -> f32 {
    let (min_h, max_h) = composer_height_bounds(viewport);
    let base = if measured.is_finite() && measured >= MIN_COMPOSER_HEIGHT {
        measured
    } else {
        DEFAULT_COMPOSER_MIN
    };
    base.clamp(min_h, max_h)
}

/// Recovers the pre-keyboard session reference height from Rune's `Cx` viewport metrics so the
/// composer minimum and custom height ratio stay stable across overlay and `resizes-content`
/// keyboards. Set `subtract_safe_bottom` when the host wraps the shell in `layout::safe_area`.
pub fn reference_viewport_height<S>(
    cx: &Cx<S>,
    visible_height: Option<f32>,
    subtract_safe_bottom: bool,
) -> Option<f32> {
    let (_, unoccluded_h) = cx.unoccluded_viewport_size();
    let [_, vis_y, _, vis_h] = cx.visible_viewport();
    if !unoccluded_h.is_finite() || unoccluded_h <= 0.0 || !vis_y.is_finite() || !vis_h.is_finite()
    {
        return visible_height;
    }
    let vis_bottom = (vis_y.max(0.0) + vis_h.max(0.0)).min(unoccluded_h);
    let raw_occluded = (unoccluded_h - vis_bottom).max(0.0);
    let keyboard_loss = if subtract_safe_bottom {
        let safe_bottom = cx.safe_area()[2];
        let resting = if safe_bottom.is_finite() && safe_bottom > 0.0 {
            safe_bottom
        } else {
            0.0
        };
        (raw_occluded - resting).max(0.0)
    } else {
        raw_occluded
    };
    if keyboard_loss > 0.0 {
        Some(match visible_height.filter(|h| h.is_finite() && *h > 0.0) {
            Some(visible) => (visible + keyboard_loss).min(unoccluded_h),
            None => unoccluded_h,
        })
    } else {
        visible_height
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SessionLayout {
    pub(crate) scroll_stack: bool,
    pub(crate) history_min: f32,
    pub(crate) composer_min: f32,
    pub(crate) composer_max: f32,
}

impl SessionLayout {
    pub fn scrolls_stack(self) -> bool {
        self.scroll_stack
    }

    pub(crate) fn history_min(self) -> f32 {
        finite_non_negative(self.history_min).unwrap_or(0.0)
    }
}

impl Default for SessionLayout {
    fn default() -> Self {
        Self {
            scroll_stack: false,
            history_min: 0.0,
            composer_min: DEFAULT_COMPOSER_MIN,
            composer_max: MAX_COMPOSER_HEIGHT,
        }
    }
}

pub(super) fn finite_positive(value: f32) -> Option<f32> {
    (value.is_finite() && value > 0.0).then_some(value)
}

fn finite_non_negative(value: f32) -> Option<f32> {
    (value.is_finite() && value >= 0.0).then_some(value)
}

fn composer_minimum_for_viewport(visible: f32) -> f32 {
    finite_positive(visible).map_or(DEFAULT_COMPOSER_MIN, |h| {
        MIN_COMPOSER_HEIGHT
            .max((h * MIN_COMPOSER_HEIGHT_RATIO).floor())
            .min(MAX_COMPOSER_HEIGHT)
    })
}

fn scrolled_history_min(stack_h: f32, touch_handle: f32) -> f32 {
    (stack_h - touch_handle).clamp(0.0, TRANSCRIPT_RESERVE)
}

pub(super) fn non_expanded_layout_with_height(
    stack_h: f32,
    top_chrome: f32,
    viewport_h: f32,
    field_space: f32,
    touch_handle: f32,
    custom_height_ratio: Option<f32>,
    reader_minimum: Option<f32>,
) -> SessionLayout {
    let avail = (stack_h - top_chrome).max(0.0);
    let reserve = reader_minimum.unwrap_or(TRANSCRIPT_RESERVE).min(avail);
    let scroll_stack = field_space < MIN_COMPOSER_HEIGHT + reader_minimum.unwrap_or_default();
    let default_min = composer_minimum_for_viewport(viewport_h);
    let (composer_min, composer_max) = if let Some(ratio) =
        custom_height_ratio.filter(|r| r.is_finite() && *r > 0.0)
    {
        let ratio_max = finite_positive(viewport_h)
            .map_or(MAX_COMPOSER_HEIGHT, |h| {
                (h * MAX_COMPOSER_HEIGHT_RATIO).floor()
            })
            .max(MIN_COMPOSER_HEIGHT);
        let max_allowed = (field_space - reserve)
            .min(ratio_max)
            .max(MIN_COMPOSER_HEIGHT);
        let min_allowed = default_min.min(max_allowed);
        let target = finite_positive(viewport_h)
            .map_or(DEFAULT_COMPOSER_MIN, |h| (h * ratio).round())
            .clamp(min_allowed, max_allowed);
        (target, target)
    } else {
        let composer_max = (field_space - reserve).clamp(MIN_COMPOSER_HEIGHT, MAX_COMPOSER_HEIGHT);
        (default_min.min(composer_max), composer_max)
    };
    SessionLayout {
        scroll_stack,
        history_min: if scroll_stack {
            scrolled_history_min(stack_h, touch_handle)
        } else {
            (field_space - composer_max).clamp(0.0, reserve)
        },
        composer_min,
        composer_max,
    }
}

pub fn session_layout<S>(
    cx: &Cx<S>,
    expanded: bool,
    has_agent: bool,
    has_attachment_error: bool,
    has_controls: bool,
    has_restore: bool,
    has_restore_error: bool,
    timeline_notice: Option<&str>,
    reference_height: Option<f32>,
) -> SessionLayout {
    session_layout_with_height(
        cx,
        expanded,
        has_agent,
        has_attachment_error,
        has_controls,
        has_restore,
        has_restore_error,
        timeline_notice,
        reference_height,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn session_layout_with_height<S>(
    cx: &Cx<S>,
    expanded: bool,
    has_agent: bool,
    has_attachment_error: bool,
    has_controls: bool,
    has_restore: bool,
    has_restore_error: bool,
    timeline_notice: Option<&str>,
    reference_height: Option<f32>,
    custom_height_ratio: Option<f32>,
    reader_minimum: Option<f32>,
) -> SessionLayout {
    let t = tokens(layout::dark());
    let control = t.metric("button", "minHeight").px();
    let line = t.text(TextRole::Body).line_px();
    let stack_h = cx
        .layout_size("session-stack")
        .and_then(|size| finite_positive(size[1]));
    let viewport_h = cx
        .layout_size("session-shell")
        .and_then(|size| finite_positive(size[1]))
        .or(stack_h);
    let controls_h = if has_controls {
        measured(cx, "transcript-controls", control)
    } else {
        0.0
    };
    let restore_h = if has_restore {
        // Either or both rows can be mounted; estimate one control until measured.
        let recovery = measured(cx, "queued-edit-recovery", 0.0);
        let fallback = if recovery > 0.0 { 0.0 } else { control };
        recovery + measured(cx, "restore-message-history", fallback)
    } else {
        0.0
    };
    let restore_error_h = if has_restore_error {
        measured(cx, "queued-prompt-error", line)
    } else {
        0.0
    };
    let notice_h = match timeline_notice {
        Some("timeline-destination-filtered") => {
            measured(cx, "timeline-destination-filtered", line)
        }
        Some(key) => measured(cx, key, control),
        None => 0.0,
    };
    let top_chrome = controls_h + restore_h + restore_error_h + notice_h;
    if expanded {
        let composer_h = viewport_h.map_or(MIN_COMPOSER_HEIGHT, composer_minimum_for_viewport);
        return SessionLayout {
            scroll_stack: true,
            history_min: stack_h.map_or(TRANSCRIPT_RESERVE, |h| scrolled_history_min(h, control)),
            composer_min: composer_h,
            composer_max: composer_h,
        };
    }
    let Some(stack_h) = stack_h else {
        if let Some(ratio) = custom_height_ratio.filter(|r| r.is_finite() && *r > 0.0)
            && let Some(ref_h) = reference_height.and_then(finite_positive)
        {
            let (target, _) = clamp_composer_height((ref_h * ratio).round(), ref_h);
            return SessionLayout {
                composer_min: target,
                composer_max: target,
                ..SessionLayout::default()
            };
        }
        return SessionLayout::default();
    };
    let gap = t.space(Space::Sm).px();
    let pad = t.space(Space::Md).px();
    let agent_h = if has_agent {
        measured(cx, "agent-panel", 0.0)
    } else {
        0.0
    };
    let error_h = if has_attachment_error {
        measured(cx, "attachment-error", t.text(TextRole::Body).line_px())
    } else {
        0.0
    };
    let chrome = match (
        cx.layout_size("composer-with-voice")
            .or_else(|| cx.layout_size("session-composer"))
            .and_then(|size| finite_positive(size[1])),
        cx.layout_size("composer")
            .and_then(|size| finite_positive(size[1])),
    ) {
        (Some(outer), Some(field)) if outer > field => outer - field,
        _ => pad * 2.0 + gap + control,
    };
    let field_space = stack_h - top_chrome - agent_h - error_h - chrome;
    let reference_h = reference_height
        .and_then(finite_positive)
        .or(viewport_h)
        .unwrap_or(stack_h);
    non_expanded_layout_with_height(
        stack_h,
        top_chrome,
        reference_h,
        field_space,
        control,
        custom_height_ratio,
        reader_minimum,
    )
}

pub fn session_surface(layout: SessionLayout) -> El {
    let root = rune::col()
        .key("session-stack")
        .w_full()
        .h_full()
        .reading_surface();
    if layout.scroll_stack {
        root.scroll(ScrollSpec {
            stick_bottom: false,
        })
    } else {
        root
    }
}

/// Keep the same path for editors, nested scroll offsets and selections
/// when a permission prompt or a resize changes the stack's scroll mode.
pub fn session_viewport(layout: SessionLayout, stack: El) -> El {
    if layout.scroll_stack {
        stack.hover_scrollbar()
    } else {
        crate::layout::plain_scroll_area(stack)
    }
}

pub fn history(layout: SessionLayout) -> El {
    let area = rune::col()
        .key("history")
        .focusable(true)
        .tab_index(-1)
        .no_focus_ring()
        .w_full()
        .grow(1.0);
    area.min_h(finite_non_negative(layout.history_min).unwrap_or(0.0))
        .scroll(ScrollSpec { stick_bottom: true })
}

pub(crate) fn history_minimum(reserve: bool) -> f32 {
    if reserve { TRANSCRIPT_RESERVE } else { 0.0 }
}

pub(super) fn input_minimum() -> f32 {
    let t = tokens(layout::dark());
    t.text(TextRole::Body).line_px() + t.space(Space::Sm).px() * 2.0
}

pub fn scroll_region() -> El {
    rune::col()
        .w_full()
        .grow(1.0)
        .min_h(input_minimum())
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
}

pub(super) fn measured<S>(cx: &Cx<S>, key: &str, fallback: f32) -> f32 {
    cx.layout_size(key)
        .and_then(|size| finite_non_negative(size[1]))
        .unwrap_or(fallback)
}
