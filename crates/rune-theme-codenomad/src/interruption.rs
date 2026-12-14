//! Session dock bounds follow interruption-dock.css and its measured usable minimum.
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

pub fn clamp_composer_height(height: f32, viewport: f32) -> (f32, f32) {
    let min_h = composer_minimum_for_viewport(viewport);
    let max_h = finite_positive(viewport)
        .map_or(MAX_COMPOSER_HEIGHT, |h| {
            (h * MAX_COMPOSER_HEIGHT_RATIO).floor()
        })
        .max(min_h);
    (height.clamp(min_h, max_h), max_h)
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

fn finite_positive(value: f32) -> Option<f32> {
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

#[cfg(test)]
fn non_expanded_layout(
    stack_h: f32,
    top_chrome: f32,
    viewport_h: f32,
    field_space: f32,
    touch_handle: f32,
) -> SessionLayout {
    non_expanded_layout_with_height(
        stack_h,
        top_chrome,
        viewport_h,
        field_space,
        touch_handle,
        None,
        None,
    )
}

fn non_expanded_layout_with_height(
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
fn input_minimum() -> f32 {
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
fn measured<S>(cx: &Cx<S>, key: &str, fallback: f32) -> f32 {
    cx.layout_size(key)
        .and_then(|size| finite_non_negative(size[1]))
        .unwrap_or(fallback)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockKind {
    Question,
    Permission,
}

fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn srgb_to_linear(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Mix two colors in sRGB space, matching CSS `color-mix(in srgb, a pct, b)`.
fn mix_color(a: rune::Color, b: rune::Color, ratio_a: f32) -> rune::Color {
    let ra = ratio_a.clamp(0.0, 1.0);
    let rb = 1.0 - ra;
    rune::Color {
        r: srgb_to_linear(linear_to_srgb(a.r) * ra + linear_to_srgb(b.r) * rb),
        g: srgb_to_linear(linear_to_srgb(a.g) * ra + linear_to_srgb(b.g) * rb),
        b: srgb_to_linear(linear_to_srgb(a.b) * ra + linear_to_srgb(b.b) * rb),
        a: (a.a * ra + b.a * rb).clamp(0.0, 1.0),
    }
}

pub enum DockHeading<'a> {
    Own {
        title: &'a str,
        session_title: Option<&'a str>,
    },
    Project {
        title: &'a str,
    },
    Origin {
        kind_label: &'a str,
        source_title: &'a str,
    },
}

pub struct DockCollapsedPill<'a, S: 'static> {
    pub label: &'a str,
    pub on_open: std::rc::Rc<dyn Fn(&mut S)>,
}

pub struct DockOriginActions<'a, S: 'static> {
    pub parent_label: Option<&'a str>,
    pub view_conversation: Option<(&'a str, std::rc::Rc<dyn Fn(&mut S, &mut rune::Tx)>)>,
}

pub struct DockExternalPreview<'a, S: 'static> {
    pub aria_label: &'a str,
    pub origin_label: &'a str,
    pub count: usize,
    pub on_open: std::rc::Rc<dyn Fn(&mut S)>,
}

pub struct DockHeader<'a, S: 'static> {
    pub kind: DockKind,
    pub heading: DockHeading<'a>,
    pub collapsed: bool,
    pub toggle_label: &'a str,
    pub toggle_tooltip: &'a str,
    pub on_toggle: std::rc::Rc<dyn Fn(&mut S)>,
    pub collapsed_pill: Option<DockCollapsedPill<'a, S>>,
    pub navigation: Option<El>,
    pub origin_actions: Option<DockOriginActions<'a, S>>,
    pub external_preview: Option<DockExternalPreview<'a, S>>,
}

pub fn dock_header<S: 'static>(spec: DockHeader<'_, S>) -> El {
    let t = tokens(layout::dark());
    let gap = t.space(Space::Sm).px();
    let accent = t.color("accent-primary");
    let bg = mix_color(accent, t.color("surface-chrome"), 0.09);
    let border = mix_color(accent, t.color("border-base"), 0.38);
    let kind_icon = match spec.kind {
        DockKind::Question => &crate::shell::icons::MESSAGE_CIRCLE_QUESTION,
        DockKind::Permission => &crate::shell::icons::SHIELD_CHECK,
    };
    let heading_size = t.number("font-size-sm").px();
    let heading_style = rune::TextStyle::new(heading_size, t.number("font-weight-semibold").px())
        .lh(heading_size * t.number("line-height-tight").px());
    let origin_title_size = t.number("font-size-lg").px();
    let origin_title_style =
        rune::TextStyle::new(origin_title_size, t.number("font-weight-semibold").px())
            .lh(origin_title_size * t.number("line-height-tight").px());
    let title_col = match spec.heading {
        DockHeading::Own {
            title,
            session_title,
        } => {
            let mut col = rune::col().shrink().min_w(0.0).gap(2.0).child(
                rune::text(title)
                    .key("pending-heading")
                    .font(heading_style)
                    .color(t.color("text-primary"))
                    .truncate(),
            );
            if let Some(session_title) = session_title.map(str::trim).filter(|s| !s.is_empty()) {
                col = col.child(
                    rune::text(session_title)
                        .key("pending-session-title")
                        .text_role(TextRole::Small)
                        .color(t.color("text-secondary"))
                        .truncate(),
                );
            }
            col
        }
        DockHeading::Project { title } => rune::col().shrink().min_w(0.0).gap(2.0).child(
            rune::text(title)
                .key("pending-heading")
                .font(heading_style)
                .color(t.color("text-primary"))
                .truncate(),
        ),
        DockHeading::Origin {
            kind_label,
            source_title,
        } => {
            if spec.collapsed {
                let single_line = format!("{kind_label} · {source_title}");
                rune::col().shrink().min_w(0.0).gap(2.0).child(
                    rune::text(single_line)
                        .key("pending-heading")
                        .font(heading_style)
                        .color(t.color("text-primary"))
                        .truncate(),
                )
            } else {
                rune::col()
                    .key("pending-heading")
                    .shrink()
                    .min_w(0.0)
                    .gap(2.0)
                    .child(
                        rune::text(format!("{kind_label} · "))
                            .key("pending-origin-kind")
                            .font(heading_style)
                            .color(t.color("text-primary"))
                            .truncate(),
                    )
                    .child(
                        rune::text(source_title)
                            .key("pending-origin-title")
                            .font(origin_title_style)
                            .color(t.color("text-primary"))
                            .wrap_anywhere(),
                    )
            }
        }
    };
    let click = spec.on_toggle.clone();
    let toggle_action = spec.on_toggle;
    let key_action = std::rc::Rc::new(move |s: &mut S, _: &mut rune::Tx| toggle_action(s));
    let toggle = rune::row()
        .key("pending-toggle")
        .role("button")
        .label(spec.toggle_label)
        .help(spec.toggle_tooltip)
        .expanded(!spec.collapsed)
        .focusable(true)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .center_y()
        .gap(gap)
        .px(t.space(Space::Xs).px())
        .py(t.space(Space::Xxs).px())
        .radius(0.0)
        .hover(t.color("surface-hover"))
        .focus_ring(1.0, -1.0, t.color("focus-ring-color"))
        .on_press(move |s: &mut S| click(s))
        .on_key(crate::primitives::enter_or_space_action(key_action))
        .child(
            crate::disclosure::selector_chevron(spec.collapsed, 14.0)
                .color(t.color("text-secondary")),
        )
        .child(rune::icon(kind_icon, 18.0).color(accent).a11y_hidden())
        .child(title_col);
    let mut top = rune::row()
        .w_full()
        .center_y()
        .justify_between()
        .gap(gap)
        .child(toggle);
    if spec.collapsed_pill.is_some() || spec.navigation.is_some() {
        let mut actions = rune::row().center_y().gap(gap);
        if let Some(pill) = spec.collapsed_pill {
            let (fg, pill_bg) =
                crate::shell::notices::sidebar::SessionBadgeKind::Permission.colors(t);
            let font_size = (t.number("font-size-xs").px() * 0.87).max(10.0);
            let font =
                rune::TextStyle::new(font_size, t.number("font-weight-medium").px()).lh(font_size);
            let open = pill.on_open;
            actions = actions.child(
                crate::chip::Chip::new(pill.label)
                    .key("pending-collapsed-pill")
                    .tone(crate::chip::ChipTone::Custom {
                        bg: pill_bg,
                        fg,
                        border: Some(fg.alpha(0.28)),
                    })
                    .border_layout()
                    .min_height(19.0)
                    .uppercase()
                    .font(font)
                    .leading_icon(&crate::shell::icons::SHIELD_ALERT, 12.0)
                    .build_button(
                        pill.label,
                        false,
                        Some(fg.alpha(0.22)),
                        true,
                        move |s: &mut S, _| open(s),
                    )
                    .expanded(false),
            );
        }
        if let Some(nav) = spec.navigation {
            actions = actions.child(nav);
        }
        top = top.child(actions);
    }
    let mut header = rune::col()
        .key("pending-header")
        .w_full()
        .gap(gap)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .fill(bg)
        .border_sides(
            if spec.collapsed {
                [1.0, 0.0, 0.0, 0.0]
            } else {
                [1.0, 0.0, 1.0, 0.0]
            },
            border,
        )
        .border_layout()
        .child(top);
    if !spec.collapsed
        && let Some(origin_actions) = spec.origin_actions
        && (origin_actions.parent_label.is_some() || origin_actions.view_conversation.is_some())
    {
        let mut row = rune::row()
            .key("pending-origin-actions")
            .w_full()
            .center_y()
            .justify_between()
            .gap(gap);
        if let Some(parent_label) = origin_actions.parent_label {
            row = row.child(
                rune::text(parent_label)
                    .key("pending-origin-parent")
                    .text_role(TextRole::Small)
                    .color(t.color("text-secondary"))
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            );
        } else {
            row = row.child(rune::el().grow(1.0));
        }
        if let Some((view_label, on_view)) = origin_actions.view_conversation {
            row = row.child(
                layout::button_tx(view_label, false, move |s, tx| on_view(s, tx))
                    .key("pending-view-conversation"),
            );
        }
        header = header.child(row);
    }
    if let Some(preview) = spec.external_preview {
        let press = preview.on_open.clone();
        let enter = preview.on_open;
        let enter_action = std::rc::Rc::new(move |s: &mut S, _: &mut rune::Tx| enter(s));
        let min_h = t.metric("button", "minHeight").px();
        let banner = rune::row()
            .key("pending-external-preview")
            .role("button")
            .label(preview.aria_label)
            .expanded(false)
            .focusable(true)
            .w_full()
            .min_w(0.0)
            .min_h(min_h)
            .center_y()
            .gap(gap)
            .px(t.space(Space::Sm).px())
            .py(t.space(Space::Xs).px())
            .radius(0.0)
            .fill(t.color("surface-control"))
            .hover(t.color("surface-interactive-hover"))
            .border(1.0, t.color("border-base"))
            .border_layout()
            .focus_ring(1.0, -1.0, t.color("focus-ring-color"))
            .on_press(move |s: &mut S| press(s))
            .on_key(crate::primitives::enter_or_space_action(enter_action))
            .child(
                rune::icon(&crate::shell::icons::CHEVRON_UP, 16.0)
                    .color(t.color("text-primary"))
                    .a11y_hidden(),
            )
            .child(
                rune::text(preview.origin_label)
                    .key("pending-external-preview-label")
                    .font(heading_style)
                    .color(t.color("text-primary"))
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            )
            .child(
                rune::text(preview.count.to_string())
                    .key("pending-external-preview-count")
                    .text_role(TextRole::Small)
                    .color(t.color("text-secondary")),
            );
        header = header.child(banner);
    }
    header
}

pub fn dock_body() -> El {
    let t = tokens(layout::dark());
    let gap = t.space(Space::Sm).px();
    rune::col()
        .key("pending-body")
        .focus_return("pending-toggle")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(gap)
        .padding(gap)
}

pub fn panel<S>(cx: &Cx<S>, picker: bool, pending: bool, has_error: bool, collapsed: bool) -> El {
    let t = tokens(layout::dark());
    let gap = t.space(Space::Sm).px();
    let control = t.metric("button", "minHeight").px();
    let mut root = rune::col()
        .key("agent-panel")
        .focus_return("composer")
        .w_full()
        .fill(t.color("surface-overlay"));
    if pending {
        root = root
            .border_sides([0.0, 0.0, 0.0, 3.0], t.color("accent-primary"))
            .border_layout();
    } else {
        root = root.gap(gap).padding(gap);
    }
    if !picker && !pending {
        return root;
    }
    let error = if has_error {
        measured(cx, "agent-error-row", control)
    } else {
        0.0
    };
    if pending && collapsed && !picker {
        let header = measured(cx, "pending-header", control + gap);
        let desired = header + if has_error { error + gap * 2.0 } else { 0.0 };
        return root.h(desired);
    }
    let header = if pending {
        measured(cx, "pending-header", control + gap)
    } else {
        0.0
    };
    let footer = if pending {
        measured(cx, "pending-actions", control)
    } else {
        0.0
    };
    let search = if picker {
        measured(cx, "model-search", input_minimum())
    } else {
        0.0
    };
    let regions = usize::from(picker) + usize::from(pending);
    let sections = usize::from(has_error) + usize::from(pending) * 2 + usize::from(picker) * 2;
    let minimum = header
        + error
        + footer
        + search
        + input_minimum() * regions as f32
        + gap * (sections + 1) as f32;
    let session = measured(cx, "session-stack", minimum);
    let shell = measured(cx, "application-shell", session);
    let window = finite_positive(cx.window_size().1).map_or(shell, |height| height.max(shell));
    // .interruption-dock max-height:min(60%,45vh), with the measured minimum winning.
    let bound = dock_bound(session, window, minimum);
    let natural_fields = if pending {
        measured(cx, "pending-fields", input_minimum())
    } else {
        0.0
    };
    let natural_models = if picker {
        measured(cx, "model-items", input_minimum())
    } else {
        0.0
    };
    let desired =
        minimum + (natural_fields + natural_models - input_minimum() * regions as f32).max(0.0);
    root = root.h(desired.min(bound));
    root
}

/// Full-width host wrapping an active interruption/picker panel so both mount and layout hooks run.
pub fn panel_host(panel: El) -> El {
    rune::el().key("agent-panel-host").w_full().child(panel)
}

fn dock_bound(session: f32, window: f32, minimum: f32) -> f32 {
    (session * 0.60).min(window * 0.45).max(minimum)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_chat_keeps_send_reachable_with_queue_notices_or_classic_voice() {
        use crate::{composer, live_voice, timeline};
        type Scene = &'static str;
        fn noop(_: &mut Scene, _: &mut rune::Tx) {}
        const SIZE: (f32, f32) = (208.0, 105.0);
        fn view(&extra: &Scene, cx: &mut Cx<Scene>) -> El {
            layout::render(cx, |cx| {
                let t = |key| crate::catalogue::message("de", key).unwrap();
                let recovery = extra == "queued-edit-recovery";
                let error = extra == "queued-prompt-error";
                let bounds =
                    session_layout(cx, false, false, false, false, recovery, error, None, None);
                let mut stack = session_surface(bounds);
                if recovery {
                    let edit = t("promptQueue.actions.edit");
                    let actions = [
                        edit,
                        t("messageItem.actions.copy"),
                        t("promptQueue.actions.cancelEdit"),
                    ]
                    .map(|label| layout::button_tx(label, false, noop));
                    stack = stack.child(
                        rune::col()
                            .key(extra)
                            .w_full()
                            .separate(Space::Xs)
                            .child(crate::form_controls::field_description(&format!(
                                "{edit} · Draft"
                            )))
                            .child(layout::action_row().children(actions)),
                    );
                } else if error {
                    stack = stack.child(
                        crate::feedback::inline_error(t("promptQueue.error.message")).key(extra),
                    );
                }
                let viewport =
                    layout::thin_scroll_bar(history(bounds).child(rune::text("Message")));
                let conversation = timeline::conversation(bounds)
                    .child(timeline::transcript_lane_with_controls(viewport, None));
                let editor = layout::composer_field(
                    layout::composer_input(&rune::TextEdit::new("Draft"), ""),
                    bounds,
                    false,
                    |_, _| {},
                    None,
                    None,
                )
                .key("composer");
                let send = composer::send_button("Send", None, "Send".into(), false, false, noop);
                let body = composer::container_base("Prompt")
                    .child(composer::editor_slot_focusable(editor, false, false, noop))
                    .child(composer::footer_bar(composer::context_row(), send));
                let voice = (extra == "voice").then(|| {
                    live_voice::classic_bar(
                        live_voice::ClassicBarProps {
                            title: t("voice.command.conversation"),
                            status: t("voice.live.status.listening"),
                            pause_or_resume_label: "Pause",
                            stop_label: "Stop",
                            disable_label: "Close",
                            paused: false,
                            has_active_playback: false,
                            compact: true,
                        },
                        noop,
                        noop,
                        noop,
                    )
                });
                let stack = stack
                    .child(timeline::panel(bounds, None, conversation))
                    .child(live_voice::stack_above_composer(voice, body));
                timeline::session_with_rail(stack, None)
            })
        }

        let mut rt = rune::Runtime::new("", view, SIZE, rune::Env::default());
        for state in [
            "",
            "queued-edit-recovery",
            "",
            "queued-prompt-error",
            "",
            "voice",
        ] {
            for _ in 0..5 {
                rt.update(|s, tx| {
                    *s = state;
                    tx.instant();
                });
                rt.frame(0.016);
            }
            rt.update(|_, tx| tx.scroll_to_bottom_instant("session-stack"));
            rt.frame(0.016);
            let elements = rt.elements();
            let send = elements
                .iter()
                .find(|e| e.key.as_deref() == Some("send"))
                .unwrap();
            let [_, y, _, h] = send.visible;
            assert!(
                send.rect[3] > 0.0 && h >= send.rect[3] - 0.5 && y >= -0.5 && y + h <= SIZE.1 + 0.5,
                "{state}: Send {:?}, visible {:?}",
                send.rect,
                send.visible
            );
        }
    }

    #[test]
    fn web_preview_makes_a_short_session_scroll_before_the_guest_disappears() {
        let reader_minimum = Some(crate::web_preview::minimum_session_height(false));
        let short =
            non_expanded_layout_with_height(200.0, 0.0, 400.0, 64.0, 27.0, None, reader_minimum);
        assert!(short.scrolls_stack());

        let roomy =
            non_expanded_layout_with_height(360.0, 0.0, 400.0, 160.0, 27.0, None, reader_minimum);
        assert!(!roomy.scrolls_stack());
        assert!(160.0 - roomy.composer_max >= reader_minimum.unwrap());
    }

    #[test]
    fn dock_bound_and_composer_layout_contract() {
        assert_eq!(TRANSCRIPT_RESERVE, 64.0);
        assert_eq!(MIN_COMPOSER_HEIGHT, 44.0);
        assert_eq!(DEFAULT_COMPOSER_MIN, 104.0);
        assert_eq!(composer_minimum_for_viewport(316.0), 44.0);
        assert_eq!(composer_minimum_for_viewport(740.0), 59.0);
        // 45vh uses the layout viewport height (e.g. 844 px) rather than visualViewport (514 px),
        // matching Solid min(60% of 410 = 246 px, 45% of 844 = 379.8 px) = 246 px.
        assert!((dock_bound(410.0, 844.0, 120.0) - 246.0).abs() < 0.01);
        assert!((dock_bound(410.0, 514.0, 120.0) - 231.3).abs() < 0.01);
        assert_eq!(scrolled_history_min(56.0, 27.0), 29.0);
        assert_eq!(scrolled_history_min(20.0, 27.0), 0.0);
        assert_eq!(scrolled_history_min(111.0, 27.0), 64.0);
        assert_eq!(scrolled_history_min(40.0, 27.0), 13.0);
        for touch_handle in [24.0_f32, 27.0, 28.0] {
            for stack_h in 0..140 {
                let a = scrolled_history_min(stack_h as f32, touch_handle);
                let b = scrolled_history_min((stack_h + 1) as f32, touch_handle);
                assert!(
                    b >= a && (b - a) <= 1.0 + f32::EPSILON,
                    "scrolled_history_min must be monotonic and continuous: touch_handle={touch_handle}, {stack_h}->{}: {a}->{b}",
                    stack_h + 1
                );
            }
        }
        // Without an active interruption, Rune applies the same fieldSpace < 44 crowding rule on
        // any tight viewport (including Chrome Android resizes-content and compact desktop windows,
        // whereas Solid limits fieldSpace crowding to coarse-pointer visualViewport occlusion),
        // keeps the empty composer floor at min(minimumForViewport(viewport_h), composer_max), and
        // caps auto-growth at 320px (MAX_COMPOSER_HEIGHT; no manual 60% drag handle).
        assert_eq!(
            non_expanded_layout(260.0, 0.0, 500.0, 160.0, 27.0),
            SessionLayout {
                scroll_stack: false,
                history_min: 64.0,
                composer_min: 44.0,
                composer_max: 96.0,
            }
        );
        assert_eq!(
            non_expanded_layout(200.0, 0.0, 420.0, 90.0, 27.0),
            SessionLayout {
                scroll_stack: false,
                history_min: 46.0,
                composer_min: 44.0,
                composer_max: 44.0,
            }
        );
        assert_eq!(
            non_expanded_layout(240.0, 0.0, 740.0, 110.0, 27.0),
            SessionLayout {
                scroll_stack: false,
                history_min: 64.0,
                composer_min: 46.0,
                composer_max: 46.0,
            }
        );
        assert_eq!(
            non_expanded_layout(600.0, 0.0, 740.0, 400.0, 27.0),
            SessionLayout {
                scroll_stack: false,
                history_min: 64.0,
                composer_min: 59.0,
                composer_max: 320.0,
            }
        );
        assert_eq!(
            non_expanded_layout(160.0, 0.0, 400.0, 44.0, 27.0),
            SessionLayout {
                scroll_stack: false,
                history_min: 0.0,
                composer_min: 44.0,
                composer_max: 44.0,
            }
        );
        assert_eq!(
            non_expanded_layout(140.0, 0.0, 320.0, 30.0, 27.0),
            SessionLayout {
                scroll_stack: true,
                history_min: 64.0,
                composer_min: 44.0,
                composer_max: 44.0,
            }
        );
        assert_eq!(
            non_expanded_layout(56.0, 0.0, 160.0, -40.0, 27.0),
            SessionLayout {
                scroll_stack: true,
                history_min: 29.0,
                composer_min: 44.0,
                composer_max: 44.0,
            }
        );
        // Visual-viewport keyboard occlusion with larger unoccluded reference height matches Solid.
        assert_eq!(
            non_expanded_layout(450.0, 0.0, 800.0, 350.0, 27.0),
            SessionLayout {
                scroll_stack: false,
                history_min: 64.0,
                composer_min: 64.0,
                composer_max: 286.0,
            }
        );
        assert_eq!(
            non_expanded_layout(180.0, 0.0, 800.0, 90.0, 27.0),
            SessionLayout {
                scroll_stack: false,
                history_min: 46.0,
                composer_min: 44.0,
                composer_max: 44.0,
            }
        );
        assert_eq!(finite_positive(f32::NAN), None);
        assert_eq!(finite_positive(f32::INFINITY), None);
        assert_eq!(finite_positive(0.0), None);
        assert_eq!(finite_non_negative(-1.0), None);
        assert_eq!(finite_non_negative(0.0), Some(0.0));
        // 60% of session wins when tighter than 45% of window.
        assert!((dock_bound(500.0, 900.0, 120.0) - 300.0).abs() < 1e-3);
        // 45% of window wins when tighter than 60% of session.
        assert!((dock_bound(700.0, 800.0, 120.0) - 360.0).abs() < 1e-3);
        // Measured usable minimum wins over both percentage bounds on short viewports.
        assert!((dock_bound(200.0, 320.0, 180.0) - 180.0).abs() < 1e-3);
    }

    #[test]
    fn panel_uses_cx_window_size_for_45vh_across_overlay_and_resizes_content() {
        #[derive(Default)]
        struct Measured {
            panel_h: f32,
        }
        fn view(_: &Measured, cx: &mut rune::Cx<Measured>) -> El {
            crate::layout::render(cx, |cx| {
                let dock = panel(cx, false, true, false, false)
                    .on_layout_tx(|s: &mut Measured, bounds, _| s.panel_h = bounds[3])
                    .child(rune::el().key("pending-header").w_full().h(32.0))
                    .child(rune::el().key("pending-fields").w_full().h(400.0))
                    .child(rune::el().key("pending-actions").w_full().h(32.0));
                crate::layout::web_root(
                    rune::col()
                        .key("application-shell")
                        .w_full()
                        .h_full()
                        .child(rune::el().w_full().h(104.0))
                        .child(
                            rune::col()
                                .key("session-stack")
                                .w_full()
                                .grow(1.0)
                                .min_h(0.0)
                                .child(dock),
                        ),
                    None,
                    cx.keyboard_inset(),
                )
            })
        }
        let mut rt = rune::Runtime::new(
            Measured::default(),
            view,
            (390.0, 844.0),
            rune::Env::default(),
        );
        let mut at = 0.0;
        let mut settle = |rt: &mut rune::Runtime<Measured>| {
            for _ in 0..4 {
                rt.frame(at);
                at += 16.0;
            }
        };
        // Overlay keyboard (330 px): shell shrinks to 514 px, session-stack to 410 px,
        // while Cx::window_size().1 stays 844 px -> min(60% of 410 = 246, 45% of 844 = 379.8) = 246.
        rt.set_keyboard_inset(330.0);
        settle(&mut rt);
        assert!(
            (rt.state.panel_h - 246.0).abs() < 0.5,
            "overlay keyboard dock bound should use 60% of session (246), got {}",
            rt.state.panel_h
        );
        // resizes-content (window shrinks to 514 px, keyboard_inset = 0):
        // min(60% of 410 = 246, 45% of 514 = 231.3) = 231.3.
        rt.set_keyboard_inset(0.0);
        rt.set_viewport((390.0, 514.0), 1.0);
        rt.set_unoccluded_viewport_size(Some((390.0, 844.0)));
        rt.set_keyboard_resizes_viewport(true);
        settle(&mut rt);
        assert!(
            (rt.state.panel_h - 231.3).abs() < 0.5,
            "resizes-content dock bound should use 45vh of shrunken window (231.3), got {}",
            rt.state.panel_h
        );
    }

    #[test]
    fn reference_viewport_height_tracks_overlay_resizes_content_safe_area_and_zoom() {
        use std::cell::Cell;

        struct Probe {
            visible_height: Option<f32>,
            subtract_safe_bottom: bool,
            zoom: f32,
            out: Cell<Option<f32>>,
        }

        fn view(s: &Probe, cx: &mut Cx<Probe>) -> El {
            if (s.zoom - 1.0).abs() > 1e-4 {
                cx.zoom(s.zoom);
            }
            s.out.set(reference_viewport_height(
                cx,
                s.visible_height,
                s.subtract_safe_bottom,
            ));
            rune::el().size(10.0, 10.0)
        }

        fn sample(
            size: (f32, f32),
            visible_height: Option<f32>,
            subtract_safe_bottom: bool,
            zoom: f32,
            configure: impl FnOnce(&mut rune::Runtime<Probe>),
        ) -> Option<f32> {
            let mut rt = rune::Runtime::new(
                Probe {
                    visible_height,
                    subtract_safe_bottom,
                    zoom,
                    out: Cell::new(None),
                },
                view,
                size,
                rune::Env::default(),
            );
            configure(&mut rt);
            rt.frame(0.0);
            rt.state.out.get()
        }

        // Desktop / closed keyboard keeps visible height unchanged.
        assert_eq!(
            sample((390.0, 844.0), Some(764.0), false, 1.0, |_| {}),
            Some(764.0)
        );
        assert_eq!(sample((390.0, 844.0), None, false, 1.0, |_| {}), None);

        // Overlay keyboard (iOS Safari / Chrome Android resizes-visual): 340 px inset.
        assert_eq!(
            sample((390.0, 844.0), Some(424.0), false, 1.0, |rt| {
                rt.set_keyboard_inset(340.0);
            }),
            Some(764.0)
        );
        // Frame 0 before session-shell lays out falls back to unoccluded viewport height.
        assert_eq!(
            sample((390.0, 844.0), None, false, 1.0, |rt| {
                rt.set_keyboard_inset(340.0);
            }),
            Some(844.0)
        );
        // Stale pre-shrink layout height never overshoots unoccluded viewport height.
        assert_eq!(
            sample((390.0, 844.0), Some(764.0), false, 1.0, |rt| {
                rt.set_keyboard_inset(340.0);
            }),
            Some(844.0)
        );

        // Overlay keyboard with visualViewport.offsetTop pan (y = 20, h = 504 -> bottom = 524, loss = 320).
        assert_eq!(
            sample((390.0, 844.0), Some(444.0), false, 1.0, |rt| {
                rt.set_visible_viewport(Some([0.0, 20.0, 390.0, 504.0]));
            }),
            Some(764.0)
        );

        // resizes-content (Firefox Android PWA / Chrome Android resizes-content):
        // window shrinks from 845 to 475, keyboard_inset stays 0, unoccluded retains 845.
        assert_eq!(
            sample((390.0, 475.0), Some(420.0), false, 1.0, |rt| {
                rt.set_unoccluded_viewport_size(Some((390.0, 845.0)));
                rt.set_keyboard_resizes_viewport(true);
            }),
            Some(790.0)
        );
        assert_eq!(
            sample((390.0, 475.0), None, false, 1.0, |rt| {
                rt.set_unoccluded_viewport_size(Some((390.0, 845.0)));
                rt.set_keyboard_resizes_viewport(true);
            }),
            Some(845.0)
        );

        // Native mobile safe_area pads by safe_bottom.max(keyboard_inset): only excess over safe_bottom is added back.
        assert_eq!(
            sample((411.0, 890.0), Some(450.0), true, 1.0, |rt| {
                rt.set_safe_area([48.0, 0.0, 34.0, 0.0]);
                rt.set_keyboard_inset(312.0);
            }),
            Some(728.0)
        );
        assert_eq!(
            sample((411.0, 890.0), Some(728.0), true, 1.0, |rt| {
                rt.set_safe_area([48.0, 0.0, 34.0, 0.0]);
                rt.set_keyboard_inset(20.0);
            }),
            Some(728.0)
        );

        // View zoom divides unoccluded and visible viewports together.
        assert_eq!(
            sample((600.0, 800.0), Some(210.0), false, 2.0, |rt| {
                rt.set_keyboard_inset(300.0);
            }),
            Some(360.0)
        );
    }
}
