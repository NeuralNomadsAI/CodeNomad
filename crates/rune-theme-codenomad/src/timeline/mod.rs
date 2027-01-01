//! Fixed-geometry timeline rail. Its caller supplies identities and active state.
pub mod icons;
pub mod preview;
pub mod search;
mod wheel;
use crate::{catalogue, generated_layout::TIMELINE_MIN_WIDTH, layout, tokens};
use rune::{El, GrowthSpec, Icon, ScrollSpec, Tx};
use std::{borrow::Cow, cell::Cell, rc::Rc};

pub const VIEWPORT: &str = "timeline";
const RAIL_WIDTH: f32 = 32.0;
const NAVIGATION_SLOT: &str = "transcript-scroll-controls-slot";
pub use rune::ScrollPos as ScrollPosition;
pub use rune::{GesturePhase, ScrollSource, WheelEvent};
pub use wheel::RailWheelOverride;

/// Subagents share the assistant glyph and keep the tool marker's tone.
pub fn tool_icon(tool_name: Option<&str>) -> &'static Icon {
    let trimmed = tool_name.map(str::trim).unwrap_or_default();
    let canonical = match trimmed.as_bytes().get(..9) {
        Some(prefix) if prefix.eq_ignore_ascii_case(b"opencode_") => &trimmed[9..],
        _ => trimmed,
    };
    if canonical.eq_ignore_ascii_case("task") || canonical.eq_ignore_ascii_case("subagent") {
        return &icons::BOT;
    }
    crate::settings::icons::content_icon(canonical)
}

/// Compact left-aligned bordered status box matching Solid `.history-navigation-status`
/// (12 px text + compact bordered tertiary retry button adjacent to the message).
pub fn status_notice<S: 'static>(
    key: &'static str,
    message: &str,
    retry_label: &str,
    on_retry: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    use crate::{Space, TextRole, layout::Layout};
    let t = tokens(layout::dark());
    let border = t.metric("gitContext", "borderBottomWidth").px();
    rune::row()
        .w_full()
        .items_center()
        .px(t.space(Space::Sm).px())
        .pt(t.space(Space::Xxs).px())
        .child(
            rune::row()
                .key(key)
                .role("status")
                .items_center()
                .flex_wrap()
                .shrink()
                .min_w(0.0)
                .gap(t.space(Space::Sm).px())
                .px(t.space(Space::Sm).px())
                .py(t.space(Space::Xxs).px())
                .fill(t.color("surface-secondary"))
                .border(border, t.color("border-base"))
                .border_layout()
                .child(
                    rune::text(message)
                        .text_role(TextRole::Label)
                        .color(t.color("text-primary"))
                        .shrink()
                        .min_w(0.0)
                        .wrap(),
                )
                .child(crate::button::tertiary_button(retry_label, false, on_retry)),
        )
}

/// Compact left-aligned bordered alert matching the timeline status surface role.
pub fn filtered_notice(key: &'static str, message: &str) -> El {
    use crate::{Space, TextRole};
    let t = tokens(layout::dark());
    let border = t.metric("gitContext", "borderBottomWidth").px();
    rune::row()
        .w_full()
        .items_center()
        .px(t.space(Space::Sm).px())
        .pt(t.space(Space::Xxs).px())
        .child(
            crate::feedback::Feedback::inline(crate::feedback::FeedbackTone::Error, message)
                .key(key)
                .text_role(TextRole::Label)
                .build()
                .fill(t.color("surface-secondary"))
                .px(t.space(Space::Sm).px())
                .py(t.space(Space::Xxs).px())
                .border(border, t.color("border-base"))
                .border_layout()
                .shrink()
                .min_w(0.0),
        )
}

pub fn navigation_status(label: &'static str) -> El {
    use crate::{Space, TextRole, layout::Layout};
    let dark = layout::dark();
    let k = &*crate::kit(dark);
    rune_kit::popover::raised(
        k,
        rune::col()
            .key("history-navigation-status")
            .role("status")
            .label_static(label)
            .pad(Space::Sm)
            .child(rune::text(label).text_role(TextRole::Label)),
        0.0,
    )
    .wheel_passes_below()
    .anchored(
        NAVIGATION_SLOT,
        rune::Side::Top,
        rune::Align::Center,
        tokens(dark).space(Space::Xs).px(),
    )
}

pub fn user_scrolled(at: ScrollPosition) -> bool {
    let (hand, instant, _) = rune::scroll_watch_state();
    hand && match at.source {
        // A wheel notch can reach the edge on the frame that updates the scroll buttons.
        ScrollSource::Direct => true,
        ScrollSource::EdgeReturn | ScrollSource::Programmatic => false,
        _ => !instant,
    }
}

pub fn rail_scrolled(at: ScrollPosition) -> bool {
    rune::scroll_watch_state().0 && at.source != rune::ScrollSource::EdgeReturn
}

pub fn fits(width: f32) -> bool {
    width >= TIMELINE_MIN_WIDTH
}

pub fn transcript_lane_with_controls(history: El, controls: Option<El>) -> El {
    rune::col()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .child(history)
        .children(controls)
}

pub fn conversation(layout: crate::interruption::SessionLayout) -> El {
    rune::row()
        .key("conversation-transcript")
        .w_full()
        .grow(1.0)
        .min_h(layout.history_min())
}

/// Stable wrapper keeping `conversation` mounted when status banners appear or clear above it.
pub fn panel(
    layout: crate::interruption::SessionLayout,
    notice: Option<El>,
    conversation: El,
) -> El {
    let panel = rune::col()
        .key("conversation-panel")
        .w_full()
        .grow(1.0)
        .children(notice)
        .child(conversation);
    if layout.scrolls_stack() {
        panel
    } else {
        panel.min_h(0.0)
    }
}

/// Fixed-width slot that isolates the timeline rail's virtualized height from flex min-content sizing.
pub fn rail_slot(rail: El) -> El {
    rune::col()
        .w(RAIL_WIDTH)
        .min_h(0.0)
        .child(rail.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
}

pub fn rail_scrollbar(rail: El) -> El {
    use crate::{Length, Space};
    let t = tokens(layout::dark());
    let (_, _, outer, viewport) = rail.wrap_scroll_area((file!(), line!(), column!()));
    let thumb = rune::Live::new([0.0; 4]);
    let update = thumb.clone();
    let drag_metrics = Rc::new(Cell::new((0.0, 0.0)));
    let metrics = drag_metrics.clone();
    let edge = t.space(Space::Xxs).px();
    let inset = t.space(Space::Xs).px();
    let width = t.length(Length::Scrollbar).px() - 2.0 * edge;
    let min_height = t.length(Length::TouchCompact).px();
    outer
        .child(viewport.chain_scroll_offset(move |at| {
            let [w, h] = at.viewport;
            let track = h - 2.0 * inset;
            let max = at.max[1];
            if max <= 0.0 || track <= 0.0 {
                metrics.set((0.0, 0.0));
                update.set([0.0; 4]);
                return;
            }
            let height = (track * h / (h + max)).clamp(min_height.min(track), track);
            let y = inset + (track - height) * (at.offset[1] / max).clamp(0.0, 1.0);
            let x = if at.direction == rune::Direction::Rtl {
                edge
            } else {
                w - width - edge
            };
            metrics.set((at.offset[1], (track - height) / max));
            update.set([x, y, width, height]);
        }))
        .child(
            rune::el()
                .key("timeline-scrollbar")
                .absolute(0.0, 0.0)
                .live_rect(&thumb)
                .radius(width / 2.0)
                .fill(t.color("scrollbar-thumb"))
                .hover(t.color("scrollbar-thumb-hover"))
                .a11y_hidden()
                .preserve_focus_on_press(true)
                .wheel_scrolls(VIEWPORT)
                // Vertical finger movement still pans the rail, even on the thumb.
                .touch_drag_axis(true)
                .on_drag_any(move |drag, tx| {
                    let (offset, scale) = drag_metrics.get();
                    match drag.phase {
                        rune::Phase::Down => drag.data = offset * scale,
                        rune::Phase::Move if scale > 0.0 && drag.dy.abs() >= drag.dx.abs() => {
                            tx.scroll_bar_to(VIEWPORT, 0.0, (drag.data + drag.dy) / scale);
                        }
                        _ => {}
                    }
                    tx.live_only();
                }),
        )
}

/// Full-height timeline column placed beside the session stack (transcript + composer),
/// holding the scrollable rail above an optional bottom scroll-corner cell.
pub fn rail_column(rail: El, scroll_corner: Option<El>) -> El {
    rune::col()
        .key("timeline-rail-column")
        .w(RAIL_WIDTH)
        .h_full()
        .min_h(0.0)
        .child(rail_slot(rail).grow(1.0))
        // The corner and the floating transcript controls occupy the same navigation slot.
        .children(scroll_corner.map(|corner| rune::row().key(NAVIGATION_SLOT).child(corner)))
}

/// Compact two-button scroll corner (`⤒` / `⤓`) at the foot of the timeline rail column,
/// matching Solid `.session-scroll-corner` (`packages/ui/src/styles/messaging/session-timeline-rail.css`):
/// each button keeps half the rail width, while the first icon aligns to its inline end (`pr(2)`)
/// and the second aligns to its inline start (`pl(2)`) so the two 9 px arrows sit centered with a 4 px gap.
#[allow(clippy::too_many_arguments)]
pub fn scroll_corner<S: 'static>(
    first_label: &'static str,
    first_reached: bool,
    first_disabled: bool,
    on_first: impl Fn(&mut S, &mut Tx) + 'static,
    latest_label: &'static str,
    latest_reached: bool,
    on_latest: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    crate::primitives::scroll_corner(
        crate::primitives::ScrollCornerLayout::SplitTowardCenter { width: RAIL_WIDTH },
        first_label,
        first_reached,
        first_disabled,
        on_first,
        latest_label,
        latest_reached,
        on_latest,
    )
}

/// Horizontal split placing the full-height timeline rail column at the inline end of the session stack.
pub fn session_with_rail(session: El, rail_column: Option<El>) -> El {
    let left = rune::col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .child(session);
    rune::row()
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .child(left)
        .children(rail_column)
}
// Chromium's CSS layout quantum is 1/64 px. Whole bands are integral even
// though their markers are not, so Rune's f32 prefix sum accumulates no drift.
const BAND: usize = 64;

fn geometry() -> (f32, f32) {
    let t = tokens(layout::dark());
    (
        t.metric("timelineMarker", "minHeight").px(),
        t.metric("timelineGap", "height").px(),
    )
}

pub fn show_marker(index: usize, tx: &mut Tx) {
    tx.scroll_to_instant(VIEWPORT, 0.0, row_top(index));
}

pub fn scroll_rail_to(target: f32, tx: &mut Tx) {
    tx.scroll_to_instant(VIEWPORT, 0.0, target);
}

pub fn glide_rail_to(target: f32, tx: &mut Tx) {
    tx.scroll_to(VIEWPORT, 0.0, target);
}

pub fn reveal_target(index: usize, at: rune::ScrollPos) -> Option<f32> {
    if at.viewport[1] <= 0.0 {
        return None;
    }
    let top = row_top(index);
    let end = top + geometry().0;
    let target = if top < at.offset[1] || end - top > at.viewport[1] {
        top
    } else if end > at.offset[1] + at.viewport[1] {
        end - at.viewport[1]
    } else {
        return None;
    };
    let clamped = target.clamp(0.0, at.max[1].max(0.0));
    ((clamped - at.offset[1]).abs() > 0.5).then_some(clamped)
}

pub fn visible_markers(at: rune::ScrollPos, count: usize) -> std::ops::Range<usize> {
    if at.viewport[1] <= 0.0 {
        return 0..0;
    }
    let (height, gap) = geometry();
    let pitch = height + gap;
    let top = at.offset[1].max(0.0);
    let first = ((top + gap) / pitch).floor() as usize;
    let last = ((top + at.viewport[1]) / pitch).ceil() as usize;
    first.min(count)..last.min(count)
}

fn row_top(index: usize) -> f32 {
    let (height, gap) = geometry();
    ((f64::from(height) + f64::from(gap)) * index as f64) as f32
}

/// Search highlight state for a timeline rail marker (mirrors Solid
/// `.message-timeline-segment-search-match` and `.message-timeline-segment-search-active`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SearchMark {
    #[default]
    None,
    Match,
    Active,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkerTone {
    User,
    Assistant,
    Secondary,
    Tool,
    Permission,
    Compaction,
}

impl MarkerTone {
    fn color_token(self) -> &'static str {
        match self {
            Self::User => "message-user-border",
            Self::Assistant => "message-assistant-border",
            Self::Secondary => "text-secondary",
            Self::Tool => "message-tool-border",
            Self::Permission => "status-error",
            Self::Compaction => "session-status-compacting-fg",
        }
    }
}

pub struct Marker<'a> {
    pub label: Cow<'a, str>,
    pub current: &'static str,
    pub glyph: &'static Icon,
    pub tone: MarkerTone,
    pub active: bool,
    pub search: SearchMark,
}

/// Width is measured on the conversation container before reserving space for the rail.
/// `version` changes whenever the ordered row keys change.
pub fn view<S: 'static>(
    width: f32,
    locale: &str,
    count: usize,
    version: u64,
    key: impl for<'a> Fn(&'a S, usize) -> Cow<'a, str> + 'static,
    marker: impl for<'a> Fn(&'a S, usize) -> Marker<'a> + 'static,
    activate: impl Fn(&mut S, &str, &mut Tx) + 'static,
    decorate: impl Fn(&S, usize, El) -> El + 'static,
) -> Option<El> {
    if !fits(width) {
        return None;
    }
    let dark = layout::dark();
    let overrides = crate::theme_context::capture_overrides();
    let t = tokens(dark);
    let (height, gap) = geometry();
    let pitch = height + gap;
    let rail = rune::col()
        .key(VIEWPORT)
        .role("navigation")
        .focusable(count != 0)
        .label_static(catalogue::message(locale, "messageTimeline.ariaLabel").unwrap())
        .w(RAIL_WIDTH)
        .h_full()
        .fill(t.color("surface-secondary"))
        .border_sides(
            [0.0, 0.0, 0.0, t.metric("timelineRail", "edgeWidth").px()],
            t.color("border-base"),
        )
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    if count == 0 {
        return Some(rail);
    }
    let style = MarkerStyle::new(dark, height);
    let activate = Rc::new(activate);
    let build = Rc::new(move |s: &S, first: usize, len: usize| {
        let last = first + len;
        let extent = len as f32 * pitch - if last == count { gap } else { 0.0 };
        crate::theme_context::with_captured_overrides(overrides.as_ref(), || {
            rune::col()
                .w_full()
                .h(extent)
                .children((first..last).map(|i| {
                    let id = key(s, i).into_owned();
                    let enter = id.clone();
                    let on_enter = activate.clone();
                    let activate = activate.clone();
                    let button = button(&style, marker(s, i))
                        .key(id.clone())
                        .pin(Some(0.0), Some((i - first) as f32 * pitch), Some(0.0), None)
                        .on_press(move |s: &mut S, tx: &mut rune::Tx| activate(s, &id, tx))
                        // Match HTML button activation; Rune reserves Return for default actions.
                        .on_key(move |s, event, tx| {
                            if event.key != rune::Key::Enter {
                                return false;
                            }
                            if !tx.key_repeat() {
                                on_enter(s, &enter, tx);
                            }
                            true
                        });
                    decorate(s, i, button)
                }))
        })
    });
    let band_count = count.div_ceil(BAND);
    let expected = ((f64::from(height) + f64::from(gap)) * count as f64 - f64::from(gap)) as f32;
    let estimate = if band_count == 1 {
        expected
    } else {
        BAND as f32 * pitch
    };
    let bands = rune::col()
        .key("timeline-bands")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows_key_with(
            band_count,
            estimate,
            crate::layout::formatted_row_key(move |_: &S, i, key| {
                use std::fmt::Write;
                let first = i * BAND;
                let len = (count - first).min(BAND);
                let _ = write!(key, "{i}");
                if first + len == count {
                    let _ = write!(key, ":{len}:last");
                }
            }),
            move |s, i| {
                let first = i * BAND;
                build(s, first, (count - first).min(BAND))
            },
        )
        .virtual_rows_version((version, count));
    let extent = rune::col()
        .key("timeline-extent")
        .w_full()
        .h(expected)
        .child(bands);
    Some(rail.child(extent))
}

// Resolve shared metrics once for the rail, including bands mounted later during scrolling.
struct MarkerStyle {
    theme: crate::ThemeRef,
    height: f32,
    border: f32,
    opacity: f32,
    glyph: f32,
    focus_width: f32,
    focus_inset: f32,
    separator_fraction: f32,
    separator_height: f32,
    found: rune_kit::FindHighlightColors,
}

impl MarkerStyle {
    fn new(dark: bool, height: f32) -> Self {
        let t = tokens(dark);
        let metric = |name| t.metric("timelineMarker", name).px();
        Self {
            theme: crate::theme(dark),
            height,
            border: metric("borderTopWidth"),
            opacity: metric("opacity"),
            glyph: t.metric("timelineGlyph", "width").px(),
            focus_width: t.metric("timelineFocus", "ringWidth").px(),
            focus_inset: -t.metric("timelineFocus", "extent").px(),
            separator_fraction: metric("separatorFraction"),
            separator_height: metric("separatorHeight"),
            found: crate::kit(dark).find_highlight_colors(),
        }
    }
}

fn button(style: &MarkerStyle, marker: Marker<'_>) -> El {
    let t = &style.theme;
    let color = t.color(marker.tone.color_token());
    let border = style.border;
    let (icon_color, icon_opacity, hover_fill) = match marker.search {
        SearchMark::Active => (t.color("text-primary"), 1.0, style.found.current_bg),
        SearchMark::Match => (t.color("text-primary"), 1.0, style.found.bg),
        SearchMark::None => (
            color,
            if marker.active { 1.0 } else { style.opacity },
            t.color("selection-neutral-strong-bg"),
        ),
    };
    let mut button = rune::row()
        .role("button")
        .focusable(true)
        .label(marker.label.into_owned())
        .w_full()
        .h(style.height)
        .center()
        .hover(hover_fill)
        .hover_group()
        .focus_ring(
            style.focus_width,
            style.focus_inset,
            t.color("accent-primary"),
        )
        .child(
            rune::icon(marker.glyph, style.glyph)
                .color(icon_color)
                .group_opacity(icon_opacity, 1.0)
                .a11y_hidden(),
        );
    if marker.active {
        // Rune's native tree and DOM bridge expose descriptions for buttons.
        button = button.description_static(marker.current);
    }
    match marker.search {
        SearchMark::Active => {
            button = button.fill(hover_fill);
            if let Some((ring, width)) = style.found.current_ring {
                button = button.border(width, ring);
            }
        }
        SearchMark::Match => button = button.fill(hover_fill),
        SearchMark::None if marker.active => {
            button = button.fill(hover_fill).border(border, color);
        }
        SearchMark::None => {
            button = button
                .child(
                    rune::el()
                        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .border(border, color)
                        .group_opacity(0.0, 1.0)
                        .a11y_hidden(),
                )
                .child(
                    rune::row()
                        .pin(Some(border), None, Some(border), Some(border))
                        .justify_center()
                        .group_opacity(style.opacity, 0.0)
                        .a11y_hidden()
                        .child(
                            rune::el()
                                .w_frac(style.separator_fraction)
                                .h(style.separator_height)
                                .fill(t.color("border-divider")),
                        ),
                );
        }
    }
    button
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn subagent_markers_use_the_assistant_glyph() {
        for name in ["task", "subagent", "opencode_task", "SUBAGENT"] {
            assert_eq!(tool_icon(Some(name)).name, icons::BOT.name);
        }
    }

    #[test]
    fn held_enter_starts_one_jump() {
        let mut rt = rune::Runtime::new(
            0usize,
            |_, _| {
                let rail = view(
                    800.0,
                    "en",
                    1,
                    0,
                    |_: &usize, _| Cow::Borrowed("target"),
                    |_, _| Marker {
                        label: Cow::Borrowed("Earlier message"),
                        current: "Current",
                        glyph: &icons::USER,
                        tone: MarkerTone::User,
                        active: false,
                        search: SearchMark::None,
                    },
                    |jumps, _, _| *jumps += 1,
                    |_, _, el| el,
                );
                rail_slot(rail.unwrap())
            },
            (800.0, 200.0),
            rune::Env::default(),
        );
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus("target", true));
        rt.frame(0.016);
        rt.key(rune::Key::Enter.into());
        rt.frame(0.016);
        assert_eq!(rt.state, 1);
        rt.repeat_key(rune::Key::Enter.into());
        rt.frame(0.016);
        assert_eq!(rt.state, 1);
    }

    #[test]
    fn last_marker_remains_reachable_across_partial_bands_growth_and_shrink() {
        struct Scene {
            count: usize,
            scroll: Rc<Cell<ScrollPosition>>,
            activated: String,
        }
        let scroll = Rc::new(Cell::new(ScrollPosition::default()));
        let mut rt = rune::Runtime::new(
            Scene {
                count: 1,
                scroll: scroll.clone(),
                activated: String::new(),
            },
            |s: &Scene, _| {
                let scroll = s.scroll.clone();
                let rail = view(
                    800.0,
                    "en",
                    s.count,
                    s.count as u64,
                    |_: &Scene, i| Cow::Owned(format!("m-{i}")),
                    |_: &Scene, i| Marker {
                        label: Cow::Owned(format!("Marker {i}")),
                        current: "Current",
                        glyph: &icons::USER,
                        tone: MarkerTone::User,
                        active: i == 0,
                        search: SearchMark::None,
                    },
                    |s: &mut Scene, key, _| s.activated = key.into(),
                    |_: &Scene, _, el| el,
                )
                .unwrap()
                .on_scroll_offset(move |pos| scroll.set(pos));
                rail_slot(rail)
            },
            (800.0, 320.0),
            rune::Env::new(false, 1.0),
        );
        let settle = |rt: &mut rune::Runtime<Scene>| {
            for _ in 0..4 {
                rt.frame(0.016);
            }
        };
        settle(&mut rt);
        // Grow past a previously measured partial band, then shrink back while at the end.
        for count in [1, 64, 65, 512, 65, 200] {
            if count > rt.state.count {
                rt.update(|_, tx| show_marker(0, tx));
                settle(&mut rt);
                assert!(rt.find("m-0").is_some());
            }
            rt.update(|s, _| s.count = count);
            settle(&mut rt);
            rt.update(|_, tx| show_marker(count - 1, tx));
            settle(&mut rt);
            let pos = scroll.get();
            assert_eq!(pos.offset[1], pos.max[1], "count={count}");
            let key = format!("m-{}", count - 1);
            let (x, y) = rt.find(&key).expect("last marker mounted");
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            settle(&mut rt);
            assert_eq!(rt.state.activated, key);
        }
    }

    #[test]
    fn tool_icon_folds_ascii_case_and_strips_prefix() {
        assert!(std::ptr::eq(
            tool_icon(None),
            &crate::settings::icons::LAYOUT_GRID
        ));
        assert!(std::ptr::eq(
            tool_icon(Some("  OpenCode_Apply_Patch  ")),
            &crate::settings::icons::LINK_2
        ));
        assert!(std::ptr::eq(
            tool_icon(Some("DIAGNOSTICS")),
            &crate::settings::icons::STETHOSCOPE
        ));
        assert!(std::ptr::eq(
            tool_icon(Some("opencode")),
            &crate::settings::icons::LAYOUT_GRID
        ));
        assert!(std::ptr::eq(
            tool_icon(Some("opencode_é")),
            &crate::settings::icons::LAYOUT_GRID
        ));
        assert!(std::ptr::eq(
            tool_icon(Some("opencode_0123456789ab")),
            &crate::settings::icons::LAYOUT_GRID
        ));
    }
}
