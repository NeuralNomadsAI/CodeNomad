//! Transcript visual chrome primitives aligned with the shared CodeNomad theme.
use crate::{
    Length, Space, TextRole,
    file_row_actions::icons as file_icons,
    git_panel, kit,
    layout::{self, Layout, dark},
    shell::icons as shell_icons,
    timeline::icons as timeline_icons,
    tokens,
};
use rune::{El, Icon, Span, TextStyle, Tx, col, icon, rich, row, text};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, State};
use std::rc::Rc;

const CHEVRON_SIZE: f32 = 12.0;
const STATUS_ICON_SIZE: f32 = 12.0;
const TODO_ICON_SIZE: f32 = 16.0;
const SPEAKER_ICON_SIZE: f32 = 14.0;
const TIMESTAMP_FONT_SIZE: f32 = 11.0;
const TODO_PILL_FONT_SIZE: f32 = 10.0;
const SCROLL_BUTTON_SIZE: f32 = 28.0;
const SCROLL_BUTTON_RADIUS: f32 = 14.0;
const SCROLL_ICON_SIZE: f32 = 14.0;
const HEADER_BAR_MIN_HEIGHT: f32 = 26.0;
const INLINE_ACTIONS_MIN_WIDTH: f32 = 280.0;
const QUEUED_INLINE_ACTIONS_MIN_WIDTH: f32 = 420.0;

/// Whether the transcript lane is wide enough to show message actions inline.
pub fn inline_actions_fit(width: f32) -> bool {
    width <= 0.0 || width >= INLINE_ACTIONS_MIN_WIDTH
}

/// The queue badge needs additional space alongside the speaker and timestamp.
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

pub fn message_rows<S: 'static>(
    count: usize,
    estimated_row_height: Option<f32>,
    key: impl for<'a> Fn(&'a S, usize) -> std::borrow::Cow<'a, str> + 'static,
    build: impl Fn(&S, usize) -> El + 'static,
) -> El {
    let appearance = dark();
    let fallback_height = tokens(appearance).length(Length::TouchTarget).px();
    let Some(estimate) = estimated_row_height.filter(|h| h.is_finite() && *h > fallback_height)
    else {
        return layout::transcript_rows(count, key, build);
    };
    let palette = crate::palettes::current();
    col()
        .w_full()
        .growth(rune::GrowthSpec::default())
        .virtual_rows(count, estimate, key, move |state, index| {
            crate::palettes::with_resolved(palette.clone(), || {
                layout::with_appearance(appearance, || build(state, index))
            })
        })
        .virtual_overscan(
            TRANSCRIPT_OVERSCAN_VIEWPORTS,
            TRANSCRIPT_OVERSCAN_EDGE_VIEWPORTS,
        )
}

// Lucide glyphs matching Solid's tool-call.tsx and message-section.tsx.
static CHECK: Icon = Icon {
    name: "lucide-check",
    view: 24.0,
    body: r#"<path d="M20 6 9 17l-5-5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static X_CIRCLE: Icon = Icon {
    name: "lucide-circle-x",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><path d="m15 9-6 6"/><path d="m9 9 6 6"/></g>"#,
};
static LOADER: Icon = Icon {
    name: "lucide-loader-circle",
    view: 24.0,
    body: r#"<path d="M21 12a9 9 0 1 1-6.219-8.56" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static ARROW_RIGHT_SQUARE: Icon = Icon {
    name: "lucide-square-arrow-right",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="18" x="3" y="3" rx="2"/><path d="M8 12h8"/><path d="m12 16 4-4-4-4"/></g>"#,
};
static ARROW_DOWN: Icon = Icon {
    name: "lucide-arrow-down",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5v14"/><path d="m19 12-7 7-7-7"/></g>"#,
};
static LAYERS: Icon = Icon {
    name: "lucide-layers",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83Z"/><path d="m22 17.65-9.17 4.16a2 2 0 0 1-1.66 0L2 17.65"/><path d="m22 12.65-9.17 4.16a2 2 0 0 1-1.66 0L2 12.65"/></g>"#,
};
static VOLUME_2: Icon = Icon {
    name: "lucide-volume-2",
    view: 24.0,
    body: r#"<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M16 9a5 5 0 0 1 0 6" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M19.364 18.364a9 9 0 0 0 0-12.728" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static STOP_SQUARE: Icon = Icon {
    name: "lucide-square-stop",
    view: 24.0,
    body: r#"<rect x="3" y="3" width="18" height="18" rx="2" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><rect x="9" y="9" width="6" height="6" rx="1" fill="currentColor" stroke="none"/>"#,
};
static SPLIT: Icon = Icon {
    name: "lucide-split",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M16 3h5v5"/><path d="M8 3H3v5"/><path d="M12 22v-8.3a4 4 0 0 0-1.172-2.872L3 3"/><path d="m15 9 6-6"/></g>"#,
};
static UNDO: Icon = Icon {
    name: "lucide-undo",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7v6h6"/><path d="M21 17a9 9 0 0 0-9-9 9 9 0 0 0-6 2.3L3 13"/></g>"#,
};
static PLAY: Icon = Icon {
    name: "lucide-play",
    view: 24.0,
    body: r#"<polygon points="5 3 19 12 5 21 5 3" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static ERASER: Icon = Icon {
    name: "lucide-eraser",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m7 21-4.3-4.3c-1-1-1-2.5 0-3.4l9.6-9.6c1-1 2.5-1 3.4 0l5.6 5.6c1 1 1 2.5 0 3.4L13 21"/><path d="M22 21H7"/><path d="m5 11 9 9"/></g>"#,
};
static CHECK_CIRCLE: Icon = Icon {
    name: "lucide-check-circle",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><path d="m9 12 2 2 4-4"/></g>"#,
};
static CIRCLE_ELLIPSIS: Icon = Icon {
    name: "lucide-circle-ellipsis",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><path d="M17 12h.01"/><path d="M12 12h.01"/><path d="M7 12h.01"/></g>"#,
};
static PAUSE_CIRCLE: Icon = Icon {
    name: "lucide-circle-pause",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><line x1="10" x2="10" y1="15" y2="9"/><line x1="14" x2="14" y1="15" y2="9"/></g>"#,
};
static MINUS_CIRCLE: Icon = Icon {
    name: "lucide-circle-minus",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><path d="M8 12h8"/></g>"#,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolStatus {
    Completed,
    Running,
    Error,
    Pending,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TodoStatus {
    Completed,
    InProgress,
    Pending,
    Cancelled,
}

fn focus_outline() -> (f32, f32) {
    let t = tokens(dark());
    (
        t.metric("windowIconFocus", "outlineWidth").px(),
        t.metric("windowIconFocus", "outlineOffset").px(),
    )
}

fn header_type_font() -> TextStyle {
    let t = tokens(dark());
    let size = t.number("font-size-sm").px();
    let weight = t.number("font-weight-medium").px();
    let lh = (size * t.number("line-height-tight").px()).ceil();
    TextStyle::new(size, weight).lh(lh)
}

fn header_title_font() -> TextStyle {
    let t = tokens(dark());
    let size = t.number("font-size-sm").px();
    let weight = t.number("font-weight-regular").px();
    let lh = (size * t.number("line-height-tight").px()).ceil();
    TextStyle::new(size, weight).lh(lh)
}

fn duration_font() -> TextStyle {
    let t = tokens(dark());
    let weight = t.number("font-weight-regular").px();
    let lh = (TIMESTAMP_FONT_SIZE * t.number("line-height-tight").px()).ceil();
    TextStyle::new(TIMESTAMP_FONT_SIZE, weight).lh(lh)
}

fn header_mono() -> TextStyle {
    let t = tokens(dark());
    let size = t.number("font-size-xs").px().max(13.0);
    let weight = t.number("font-weight-regular").px();
    let lh = (size * t.number("line-height-tight").px()).ceil();
    TextStyle::new(size, weight).lh(lh).mono()
}

fn header_label_font() -> TextStyle {
    let t = tokens(dark());
    let size = t.number("font-size-xs").px();
    let weight = t.number("font-weight-medium").px();
    let lh = (size * t.number("line-height-tight").px()).ceil();
    TextStyle::new(size, weight).lh(lh)
}

fn reasoning_model_font() -> TextStyle {
    let t = tokens(dark());
    let size = t.number("font-size-xs").px();
    let weight = t.number("font-weight-regular").px();
    TextStyle::new(size, weight).lh(size)
}

/// Reasoning body typography matching Solid `.message-reasoning-text` (mono, xs, tight line height).
pub fn reasoning_text_style() -> TextStyle {
    let t = tokens(dark());
    let size = t.number("font-size-xs").px();
    let weight = t.number("font-weight-regular").px();
    let lh = (size * t.number("line-height-tight").px()).ceil();
    TextStyle::new(size, weight).lh(lh).mono()
}

/// Applies Solid `.message-reasoning-text` typography and primary text color to a reasoning body element.
pub fn reasoning_text(el: El) -> El {
    let t = tokens(dark());
    el.font(reasoning_text_style())
        .color(t.color("text-primary"))
}

/// System message body typography matching Solid `system-message.tsx` `<pre>` (`font-mono text-xs`).
pub fn system_text_style() -> TextStyle {
    let t = tokens(dark());
    let size = t.number("font-size-xs").px();
    let weight = t.number("font-weight-regular").px();
    let lh = (size * t.number("line-height-normal").px()).ceil();
    TextStyle::new(size, weight).lh(lh).mono()
}

/// Applies Solid `system-message.tsx` `<pre>` typography and secondary text color to a system body element.
pub fn system_text(el: El) -> El {
    let t = tokens(dark());
    el.font(system_text_style())
        .color(t.color("text-secondary"))
}

fn hover_actions(actions: Vec<El>, reveal: bool) -> El {
    row()
        .items_center()
        .gap(0.0)
        .motion(rune::Spring::NONE)
        .group_opacity(if reveal { 1.0 } else { 0.0 }, 1.0)
        .children(actions)
}

/// Compact muted duration caption matching Solid `.message-duration` and `.message-reasoning-duration`.
pub fn duration_text(label: String) -> El {
    let t = tokens(dark());
    text(label)
        .font(duration_font())
        .color(t.color("text-muted"))
}

/// Status indicator paired with an optional muted duration caption in tool headers.
pub fn duration_row(status: El, label: Option<String>) -> El {
    let t = tokens(dark());
    row()
        .items_center()
        .shrink()
        .min_w(0.0)
        .gap(t.space(Space::Sm).px())
        .child(status)
        .children(label.map(duration_text))
}

/// Primary title styling for reasoning and group headers matching Solid `.message-part-header-title`.
pub fn part_header_title(el: El) -> El {
    let t = tokens(dark());
    el.font(header_title_font())
        .color(t.color("message-part-header-title"))
        .truncate()
        .shrink()
        .min_w(0.0)
}

/// Combined tool type + detail headline using Solid's two-tier sans typography while keeping one accessible name.
pub fn part_header_text(tool_type: &str, detail: Option<&str>) -> El {
    let t = tokens(dark());
    let type_color = t.color("message-part-header-type");
    let title_color = t.color("message-part-header-title");
    let type_weight = t.number("font-weight-medium").px();
    let trimmed_detail = detail.map(str::trim).filter(|s| !s.is_empty());
    let full = match trimmed_detail {
        Some(detail) if !tool_type.is_empty() => format!("{tool_type} {detail}"),
        Some(detail) => detail.to_owned(),
        None => tool_type.to_owned(),
    };
    let spans = if tool_type.is_empty() {
        Vec::new()
    } else {
        vec![
            Span::new(0, tool_type.len())
                .color(type_color)
                .weight(type_weight),
        ]
    };
    rich(full, spans)
        .font(header_title_font())
        .color(title_color)
        .truncate()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
}

fn chevron(expanded: bool) -> El {
    let t = tokens(dark());
    crate::disclosure::chevron_rtl(expanded, CHEVRON_SIZE).color(t.color("text-secondary"))
}

fn bare_action<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    description: Option<&str>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = dark();
    let t = tokens(dark);
    let mut k = kit(dark).clone();
    k.elevation.button_neutral = Vec::new();
    k.c.icon_muted = t
        .color("icon-button-color")
        .alpha(t.number("icon-button-idle-opacity").px());
    k.c.icon_base = t.color("icon-button-hover-color");
    k.c.hover = rune::Color::TRANSPARENT;
    let action = Rc::new(press);
    let on_press = action.clone();
    let mut button = IconButton::new(glyph)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .label(label)
        .help(description.unwrap_or(label))
        .disabled(disabled)
        .state(if disabled {
            State::Disabled
        } else {
            State::Rest
        })
        .on_press_tx(move |s, tx| on_press(s, tx))
        .build(&k);
    if let Some(description) = description {
        button = button.description(description);
    }
    if disabled {
        button
    } else {
        button.on_key(layout::enter_action(action))
    }
}

#[derive(Clone, Copy)]
pub enum QueuedActionIcon {
    Steer,
    Requeue,
    Edit,
    Remove,
}

impl QueuedActionIcon {
    fn glyph(self) -> &'static Icon {
        match self {
            Self::Steer => &PLAY,
            Self::Requeue => &UNDO,
            Self::Edit => &shell_icons::PENCIL,
            Self::Remove => &shell_icons::TRASH,
        }
    }

    pub fn button<S: 'static>(
        self,
        label: &str,
        disabled: bool,
        press: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> El {
        bare_action(self.glyph(), label, None, disabled, press)
    }

    pub fn menu_icon(self) -> El {
        crate::launcher::menu_icon(self.glyph())
    }
}

/// Borderless message header copy action matching Solid `.message-action-button`.
pub fn copy_action<S: 'static>(label: &str, press: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    bare_action(kit(dark()).glyph.copy, label, None, false, press)
}

/// Borderless message header fork action matching Solid `.message-action-button`.
pub fn fork_action<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    bare_action(&SPLIT, label, None, disabled, press)
}

/// Borderless message header revert/edit action matching Solid `.message-action-button`.
pub fn revert_action<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    bare_action(&UNDO, label, None, disabled, press)
}

/// Borderless message header prune technical parts action matching Solid `.message-action-button`.
pub fn prune_action<S: 'static>(
    label: &str,
    description: Option<&str>,
    loading: bool,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let glyph = if loading { &LOADER } else { &ERASER };
    bare_action(glyph, label, description, disabled || loading, press)
}

pub fn pruning_menu_trigger(label: &str, description: &str) -> El {
    IconButton::new(&LOADER)
        .label(label)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .build(&kit(dark()))
        .description(description)
}

/// Modal error alert dialog for failed message actions with accessible `alertdialog` role,
/// `alert` message text, and Escape/Enter/OK dismissal.
pub fn error_dialog<S: 'static>(
    title: &str,
    message: &str,
    ok_label: &str,
    dismiss: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = dark();
    let t = tokens(dark);
    let dismiss = Rc::new(dismiss);
    let ok = rune_kit::Button::new(ok_label)
        .variant(rune_kit::ButtonVariant::Submit)
        .on_press_tx({
            let dismiss = dismiss.clone();
            move |s, tx| dismiss(s, tx)
        })
        .build(&kit(dark))
        .key("message-action-error-ok")
        .autofocus();
    let enter = dismiss.clone();
    let card = col()
        .w_full()
        .max_w(t.length(Length::TouchTarget).px() * 10.0)
        .pad(Space::Lg)
        .separate(Space::Md)
        .role("alertdialog")
        .label(title)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(
            text(title)
                .text_role(TextRole::Title)
                .color(t.color("status-error"))
                .role("heading")
                .wrap(),
        )
        .child(
            text(message)
                .key("message-action-error")
                .role("alert")
                .wrap(),
        )
        .child(row().w_full().justify_end().child(ok))
        .on_key(move |s: &mut S, key, tx| {
            if key.key != rune::Key::Enter || key.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                enter(s, tx);
            }
            true
        })
        .modal_tx(true, move |s, tx| dismiss(s, tx));
    col()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .fill(t.color("overlay-scrim"))
        .child(card)
}

/// Borderless message header TTS read-aloud toggle matching Solid `SpeechActionButton`.
pub fn speak_action<S: 'static>(
    label: &str,
    loading: bool,
    playing: bool,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let glyph = if loading {
        &LOADER
    } else if playing {
        &STOP_SQUARE
    } else {
        &VOLUME_2
    };
    icon_toggle(glyph, label, playing, disabled, press)
}

pub fn icon_action<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    bare_action(glyph, label, None, disabled, press)
}

pub fn icon_toggle<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    active: bool,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = dark();
    let t = tokens(dark);
    let mut k = kit(dark).clone();
    k.elevation.button_neutral = Vec::new();
    let active_on = active && !disabled;
    let active_fill = if active_on {
        let (pressed, hover) = t.icon_toggle_active_fills();
        k.c.hover = hover;
        k.c.pressed = pressed;
        k.c.icon_muted = t.color("text-primary");
        k.c.icon_base = t.color("text-primary");
        Some(pressed)
    } else {
        k.c.icon_muted = t
            .color("icon-button-color")
            .alpha(t.number("icon-button-idle-opacity").px());
        k.c.icon_base = t.color("icon-button-hover-color");
        k.c.hover = t.color("surface-hover");
        None
    };
    let action = Rc::new(press);
    let on_press = action.clone();
    let mut button = IconButton::new(glyph)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .label(label)
        .help(label)
        .disabled(disabled)
        .state(if disabled {
            State::Disabled
        } else {
            State::Rest
        })
        .on_press_tx(move |s, tx| on_press(s, tx))
        .build(&k)
        .checked(active);
    if let Some(fill) = active_fill {
        button = button.fill(fill);
    }
    if disabled {
        button
    } else {
        button.on_key(layout::enter_action(action))
    }
}

pub fn wrap_button<S: 'static>(
    label: &str,
    active: bool,
    disabled: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    icon_toggle(
        &git_panel::WRAP_TEXT,
        label,
        active,
        disabled,
        move |s, _| {
            press(s);
        },
    )
}

pub fn diff_mode_button<S: 'static>(
    label: &str,
    split: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let glyph = if split {
        &git_panel::ROWS
    } else {
        &git_panel::COLUMNS
    };
    icon_toggle(glyph, label, split, false, move |s, _| press(s))
}

pub fn arguments_button<S: 'static>(
    label: &str,
    active: Option<bool>,
    press: impl Fn(&mut S) + 'static,
) -> El {
    match active {
        Some(open) => icon_toggle(&ARROW_RIGHT_SQUARE, label, open, false, move |s, _| {
            press(s);
        }),
        None => icon_action(&ARROW_RIGHT_SQUARE, label, false, move |s, _| press(s)),
    }
}

pub fn goto_session_button<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    icon_action(&file_icons::EXTERNAL_LINK, label, disabled, press)
}

pub fn background_button<S: 'static>(label: &str, press: impl Fn(&mut S) + 'static) -> El {
    icon_action(&LAYERS, label, false, move |s, _| press(s))
}

pub fn delete_button<S: 'static>(
    label: &str,
    disabled: bool,
    loading: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let glyph = if loading {
        &LOADER
    } else {
        &crate::launcher::TRASH
    };
    icon_action(glyph, label, disabled || loading, move |s, _| press(s))
}

pub fn tool_status(status: ToolStatus, label: &str) -> El {
    let t = tokens(dark());
    let (glyph, color) = match status {
        ToolStatus::Completed => (Some(&CHECK), t.color("status-success")),
        ToolStatus::Running => (Some(&LOADER), t.color("status-warning")),
        ToolStatus::Error => (Some(&X_CIRCLE), t.color("status-error")),
        ToolStatus::Pending => (Some(&shell_icons::HOURGLASS), t.color("text-secondary")),
        ToolStatus::Unknown => (None, t.color("text-secondary")),
    };
    let mut style = t.text(TextRole::Small);
    style.weight = t.number("font-weight-medium").px();
    row()
        .items_center()
        .gap(t.space(Space::Xs).px())
        .role("status")
        .children(glyph.map(|g| icon(g, STATUS_ICON_SIZE).color(color).a11y_hidden()))
        .child(text(label).font(style).color(color))
}

#[allow(clippy::too_many_arguments)]
pub fn tool_header<S: 'static>(
    toggle_key: String,
    tool_type: &str,
    detail: Option<&str>,
    expanded: bool,
    status: El,
    actions: Vec<El>,
    reveal_actions: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(dark());
    let (outline, _) = focus_outline();
    let action = Rc::new(move |s: &mut S, _: &mut Tx| press(s));
    let on_press = action.clone();
    let toggle = row()
        .key(toggle_key)
        .grow(1.0)
        .min_w(0.0)
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .py(t.space(Space::Xs).px())
        .pr(t.space(Space::Sm).px())
        .role("button")
        .expanded(expanded)
        .focusable(true)
        .hover(t.color("message-part-hover"))
        .focus_ring(outline, -outline, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(layout::enter_action(action))
        .child(chevron(expanded))
        .child(part_header_text(tool_type, detail))
        .child(status);
    row()
        .w_full()
        .items_center()
        .gap(t.space(Space::Xxs).px())
        .pr(t.space(Space::Md).px())
        .hover(t.color("message-part-hover"))
        .hover_group()
        .child(toggle)
        .children((!actions.is_empty()).then(|| hover_actions(actions, reveal_actions)))
}

/// Borderless tool container with a single bordered `surface-code` inset body, matching Solid `.tool-call`.
pub fn tool_card(header: El, body: Option<El>, diagnostics: Option<El>) -> El {
    let t = tokens(dark());
    let card = col()
        .w_full()
        .fill(t.color("message-assistant-bg"))
        .child(header);
    let card = if let Some(body) = body {
        card.child(
            col()
                .w_full()
                .pl(t.space(Space::Md).px())
                .pr(t.space(Space::Md).px())
                .pb(t.space(Space::Xs).px())
                .child(
                    col()
                        .w_full()
                        .fill(t.color("surface-code"))
                        .border(1.0, t.color("border-base"))
                        .border_layout()
                        .pad(Space::Sm)
                        .separate(Space::Sm)
                        .child(body),
                ),
        )
    } else {
        card
    };
    card.children(diagnostics)
}

/// Borderless tool container for bodies that already draw their own outer `border-base` frame
/// (diffs, framed code blocks, todo lists), avoiding nested double borders.
pub fn tool_card_framed(header: El, body: Option<El>, diagnostics: Option<El>) -> El {
    let t = tokens(dark());
    let card = col()
        .w_full()
        .fill(t.color("message-assistant-bg"))
        .child(header);
    let card = if let Some(body) = body {
        card.child(
            col()
                .w_full()
                .pl(t.space(Space::Md).px())
                .pr(t.space(Space::Md).px())
                .pb(t.space(Space::Xs).px())
                .child(body),
        )
    } else {
        card
    };
    card.children(diagnostics)
}

/// Reasoning card header matching Solid `.message-reasoning-header`: chevron, muted type label,
/// primary truncated title + duration + optional inline muted agent/model metadata, and borderless
/// right-side actions (Copy / Delete) revealed on hover or keyboard focus on desktop.
#[allow(clippy::too_many_arguments)]
pub fn reasoning_header<S: 'static>(
    toggle_key: String,
    type_label: &str,
    title_el: El,
    agent_meta: Option<&str>,
    actions: Vec<El>,
    reveal_actions: bool,
    expanded: bool,
    disabled: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(dark());
    let (outline, _) = focus_outline();
    let action = Rc::new(move |s: &mut S, _: &mut Tx| press(s));
    let on_press = action.clone();
    let mut toggle = row()
        .key(toggle_key)
        .grow(1.0)
        .min_w(0.0)
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .py(t.space(Space::Xs).px())
        .pr(t.space(Space::Sm).px())
        .role("button")
        .expanded(expanded)
        .disabled(disabled)
        .focusable(!disabled)
        .hover(t.color("message-part-hover"))
        .focus_ring(outline, -outline, t.color("focus-ring-color"));
    if !disabled {
        toggle = toggle.child(chevron(expanded));
    }
    if !type_label.is_empty() {
        toggle = toggle.child(
            text(type_label)
                .font(header_type_font())
                .color(t.color("message-part-header-type")),
        );
    }
    toggle = toggle.child(title_el.shrink().min_w(0.0));
    if let Some(meta) = agent_meta.map(str::trim).filter(|m| !m.is_empty()) {
        toggle = toggle.child(
            text(meta)
                .font(reasoning_model_font())
                .color(t.color("text-muted"))
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    }
    let toggle = if disabled {
        toggle
    } else {
        toggle
            .on_press_tx(move |s, tx| on_press(s, tx))
            .on_key(layout::enter_action(action))
    };
    row()
        .w_full()
        .items_center()
        .gap(t.space(Space::Xxs).px())
        .pr(t.space(Space::Md).px())
        .hover(t.color("message-part-hover"))
        .hover_group()
        .child(toggle)
        .children((!actions.is_empty()).then(|| hover_actions(actions, reveal_actions)))
}

/// Borderless reasoning card matching Solid `.message-reasoning-card` with `.message-reasoning-body`
/// + `.message-reasoning-output` (`--surface-code` fill, `--border-strong` frame, 12 px padding).
pub fn reasoning_card(header: El, body: Option<El>) -> El {
    let t = tokens(dark());
    let card = col()
        .w_full()
        .fill(t.color("message-assistant-bg"))
        .child(header);
    if let Some(body) = body {
        let inset = t.space(Space::Md).px();
        card.child(
            col().w_full().px(inset).pb(inset).child(
                col()
                    .w_full()
                    .fill(t.color("surface-code"))
                    .border(1.0, t.color("border-strong"))
                    .border_layout()
                    .pad(Space::Md)
                    .separate(Space::Sm)
                    .child(body),
            ),
        )
    } else {
        card
    }
}

/// Group container matching Solid `.message-technical-group` (`background-color: var(--message-assistant-bg)`),
/// keeping the indented reasoning/tool rail flush against the assistant surface with no dark canvas gutter.
pub fn technical_group(header: Option<El>, parts: Option<El>) -> El {
    let t = tokens(dark());
    col()
        .w_full()
        .min_w(0.0)
        .fill(t.color("message-assistant-bg"))
        .children(header)
        .children(parts)
}

/// Indented children container for an expanded reasoning group matching Solid
/// `.message-technical-group-parts.message-reasoning-group-parts` (BA3).
pub fn reasoning_group_parts(rtl: bool) -> El {
    let t = tokens(dark());
    let margin = 7.0;
    let pad = t.space(Space::Md).px();
    let borders = if rtl {
        [0.0, 1.0, 0.0, 0.0]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    };
    let base = col()
        .w_full()
        .min_w(0.0)
        .gap(1.0)
        .border_sides(borders, t.color("border-base"))
        .border_layout();
    if rtl {
        base.mr(margin).pr(pad)
    } else {
        base.ml(margin).pl(pad)
    }
}

/// Indented children container for an expanded tool group matching Solid
/// `.message-technical-group-parts` (BA3).
pub fn technical_group_parts(rtl: bool) -> El {
    let t = tokens(dark());
    let pad = 20.0;
    let borders = if rtl {
        [0.0, 1.0, 0.0, 0.0]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    };
    let base = col()
        .w_full()
        .min_w(0.0)
        .border_sides(borders, t.color("border-base"))
        .border_layout();
    if rtl { base.pr(pad) } else { base.pl(pad) }
}

/// Bordered todo list matching Solid `.tool-call-todos`.
pub fn todo_list(items: Vec<El>) -> El {
    let t = tokens(dark());
    col()
        .role("list")
        .w_full()
        .border(1.0, t.color("border-base"))
        .border_layout()
        .children(items)
}

/// Single todo item row matching Solid `.tool-call-todo-item` with Lucide status icon and pill.
pub fn todo_item(status: TodoStatus, content: &str, status_label: &str, first: bool) -> El {
    let t = tokens(dark());
    let (glyph, icon_color, text_color, pill_bg, pill_fg) = match status {
        TodoStatus::Completed => (
            &CHECK_CIRCLE,
            t.color("status-success"),
            t.color("text-secondary"),
            t.color("badge-success-bg"),
            t.color("status-success"),
        ),
        TodoStatus::InProgress => (
            &CIRCLE_ELLIPSIS,
            t.color("accent-primary"),
            t.color("text-primary"),
            t.color("badge-neutral-bg"),
            t.color("text-primary"),
        ),
        TodoStatus::Cancelled => (
            &MINUS_CIRCLE,
            t.color("status-error"),
            t.color("text-secondary"),
            t.color("status-error-bg"),
            t.color("status-error"),
        ),
        TodoStatus::Pending => (
            &PAUSE_CIRCLE,
            t.color("text-muted"),
            t.color("text-primary"),
            t.color("surface-hover"),
            t.color("text-muted"),
        ),
    };
    let pill_font = TextStyle::new(TODO_PILL_FONT_SIZE, t.number("font-weight-medium").px())
        .lh((TODO_PILL_FONT_SIZE * t.number("line-height-tight").px()).ceil())
        .tracking(TODO_PILL_FONT_SIZE * 0.08);
    let pill = row()
        .items_center()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .radius(t.length(crate::Length::ChipRadius).px())
        .fill(pill_bg)
        .child(
            text(status_label.to_uppercase())
                .label(status_label)
                .font(pill_font)
                .color(pill_fg),
        );
    let mut item = row()
        .role("listitem")
        .w_full()
        .items_center()
        .gap(t.space(Space::Sm).px())
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .fill(t.color("surface-secondary"));
    if !first {
        item = item
            .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base"))
            .border_layout();
    }
    item.child(icon(glyph, TODO_ICON_SIZE).color(icon_color).a11y_hidden())
        .child(
            text(content)
                .font(header_title_font())
                .color(text_color)
                .wrap()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .child(pill)
}

/// Empty todo list notice matching Solid `.tool-call-todo-empty`.
pub fn todo_empty(label: &str) -> El {
    let t = tokens(dark());
    text(label)
        .font(header_title_font())
        .color(t.color("text-muted"))
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
}

pub fn io_section_header<S: 'static>(
    toggle_key: String,
    title: &str,
    expanded: bool,
    action_el: Option<El>,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(dark());
    let (outline, _) = focus_outline();
    let action = Rc::new(move |s: &mut S, _: &mut Tx| press(s));
    let on_press = action.clone();
    let toggle = row()
        .key(toggle_key)
        .grow(1.0)
        .min_w(0.0)
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .px(t.space(Space::Sm).px())
        .role("button")
        .expanded(expanded)
        .focusable(true)
        .hover(t.color("message-part-hover"))
        .focus_ring(outline, -outline, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(layout::enter_action(action))
        .child(chevron(expanded))
        .child(
            text(title)
                .font(header_label_font())
                .color(t.color("text-secondary"))
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        );
    row()
        .w_full()
        .items_center()
        .fill(t.color("surface-secondary"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .pr(t.space(Space::Xs).px())
        .child(toggle)
        .children(action_el)
}

pub fn io_section_label(title: &str, error: bool, action_el: Option<El>) -> El {
    let t = tokens(dark());
    row()
        .w_full()
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .px(t.space(Space::Sm).px())
        .fill(t.color("surface-secondary"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(
            text(title)
                .font(header_label_font())
                .color(t.color(if error {
                    "status-error"
                } else {
                    "text-secondary"
                }))
                .grow(1.0)
                .truncate(),
        )
        .children(action_el)
}

pub fn nested_tool_header<S: 'static>(
    toggle_key: Option<String>,
    name: &str,
    expanded: bool,
    status: ToolStatus,
    status_label: &str,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(dark());
    let badge = tool_status(status, status_label);
    let Some(key) = toggle_key else {
        return row()
            .w_full()
            .min_h(HEADER_BAR_MIN_HEIGHT)
            .items_center()
            .gap(t.space(Space::Xs).px())
            .px(t.space(Space::Sm).px())
            .child(
                text(name)
                    .font(header_title_font())
                    .color(t.color("message-part-header-title"))
                    .truncate()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0),
            )
            .child(badge);
    };
    let (outline, _) = focus_outline();
    let action = Rc::new(move |s: &mut S, _: &mut Tx| press(s));
    let on_press = action.clone();
    row()
        .key(key)
        .w_full()
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .px(t.space(Space::Sm).px())
        .role("button")
        .expanded(expanded)
        .focusable(true)
        .hover(t.color("message-part-hover"))
        .focus_ring(outline, -outline, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(layout::enter_action(action))
        .child(chevron(expanded))
        .child(
            text(name)
                .font(header_title_font())
                .color(t.color("message-part-header-title"))
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .child(badge)
}

#[allow(clippy::too_many_arguments)]
pub fn group_header<S: 'static>(
    toggle_key: String,
    label: &str,
    detail: Option<El>,
    meta: Vec<String>,
    expanded: bool,
    disabled: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    group_header_with_actions(
        toggle_key,
        None,
        label,
        detail,
        meta,
        Vec::new(),
        false,
        false,
        expanded,
        disabled,
        press,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn group_header_with_actions<S: 'static>(
    toggle_key: String,
    agent_meta: Option<&str>,
    label: &str,
    detail: Option<El>,
    meta: Vec<String>,
    actions: Vec<El>,
    reveal_actions: bool,
    running: bool,
    expanded: bool,
    disabled: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(dark());
    let (outline, _) = focus_outline();
    let action = Rc::new(move |s: &mut S, _: &mut Tx| press(s));
    let on_press = action.clone();
    let mut trigger = row()
        .key(toggle_key)
        .grow(1.0)
        .min_w(0.0)
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .py(t.space(Space::Xs).px())
        .pr(t.space(Space::Sm).px())
        .role("button")
        .expanded(expanded)
        .disabled(disabled)
        .focusable(!disabled)
        .hover(t.color("message-part-hover"))
        .focus_ring(outline, -outline, t.color("focus-ring-color"))
        .child(chevron(expanded))
        .children(running.then(|| {
            icon(&LOADER, t.length(crate::Length::Icon).px())
                .key("tool-group-spinner")
                .color(t.color("text-secondary"))
                .a11y_hidden()
                .looping(rune::LoopSpec::rotation(1.0))
        }));
    if let Some(meta) = agent_meta.map(str::trim).filter(|m| !m.is_empty()) {
        trigger = trigger.child(
            text(format!("· {meta}"))
                .font(header_title_font())
                .color(t.color("text-muted"))
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    }
    if !label.is_empty() {
        trigger = trigger.child(
            text(label)
                .font(header_type_font())
                .color(t.color("message-part-header-type")),
        );
    }
    trigger = trigger.children(detail);
    for item in meta {
        trigger = trigger.child(
            text(format!("· {item}"))
                .font(duration_font())
                .color(t.color("text-muted")),
        );
    }
    let trigger = if disabled {
        trigger
    } else {
        trigger
            .on_press_tx(move |s, tx| on_press(s, tx))
            .on_key(layout::enter_action(action))
    };
    row()
        .w_full()
        .items_center()
        .gap(t.space(Space::Xxs).px())
        .pr(t.space(Space::Md).px())
        .hover(t.color("message-part-hover"))
        .hover_group()
        .child(trigger)
        .children((!actions.is_empty()).then(|| hover_actions(actions, reveal_actions)))
}

#[allow(clippy::too_many_arguments)]
pub fn patch_file_card<S: 'static>(
    card_key: String,
    toggle: Option<(String, String, bool, Box<dyn Fn(&mut S)>)>,
    heading: El,
    stats: Option<(usize, usize)>,
    body: Option<El>,
    diagnostics: Option<El>,
) -> El {
    let t = tokens(dark());
    let (outline, _) = focus_outline();
    let mut header = row()
        .w_full()
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .border_layout();
    if let Some((toggle_key, toggle_label, expanded, press)) = toggle {
        let action = Rc::new(move |s: &mut S, _: &mut Tx| press(s));
        let on_press = action.clone();
        header = header.child(
            row()
                .key(toggle_key)
                .size(20.0, 20.0)
                .center()
                .role("button")
                .label(toggle_label)
                .expanded(expanded)
                .focusable(true)
                .hover(t.color("message-part-hover"))
                .focus_ring(outline, -outline, t.color("focus-ring-color"))
                .on_press_tx(move |s, tx| on_press(s, tx))
                .on_key(layout::enter_action(action))
                .child(chevron(expanded)),
        );
    }
    header = header.child(
        row()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .items_center()
            .child(heading),
    );
    if let Some((additions, deletions)) = stats
        && (additions > 0 || deletions > 0)
    {
        let mut counts = row().items_center().gap(t.space(Space::Xs).px());
        if additions > 0 {
            counts = counts.child(
                text(format!("+{additions}"))
                    .font(header_mono())
                    .color(t.color("status-success")),
            );
        }
        if deletions > 0 {
            counts = counts.child(
                text(format!("-{deletions}"))
                    .font(header_mono())
                    .color(t.color("status-error")),
            );
        }
        header = header.child(counts);
    }
    let mut card = col()
        .key(card_key)
        .w_full()
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(header);
    if let Some(body) = body {
        card = card.child(
            col()
                .w_full()
                .pad(Space::Sm)
                .separate(Space::Sm)
                .child(body),
        );
    }
    if let Some(diag) = diagnostics {
        card = card.child(
            col()
                .w_full()
                .px(t.space(Space::Sm).px())
                .pb(t.space(Space::Sm).px())
                .child(diag),
        );
    }
    card
}

pub fn code_block_frame(language: Option<&str>, actions: Vec<El>, body: El) -> El {
    let t = tokens(dark());
    let label = language
        .filter(|lang| !lang.trim().is_empty())
        .map(str::to_ascii_uppercase);
    let header = row()
        .w_full()
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .pl(t.space(Space::Sm).px())
        .pr(t.space(Space::Xs).px())
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .border_layout()
        .child(
            text(label.unwrap_or_default())
                .font(header_label_font())
                .color(t.color("text-primary"))
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .children(actions);
    col()
        .w_full()
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(header)
        .child(body)
}

pub fn diff_frame(aria_label: &str, title: Option<&str>, actions: Vec<El>, body: El) -> El {
    let t = tokens(dark());
    let header = row()
        .w_full()
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .pl(t.space(Space::Sm).px())
        .pr(t.space(Space::Xs).px())
        .role("group")
        .label(aria_label)
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .border_layout()
        .child(
            text(title.unwrap_or_default())
                .font(header_label_font())
                .color(t.color("text-primary"))
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .children(actions);
    col()
        .w_full()
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(header)
        .child(body)
}

pub fn message_header(
    is_user: bool,
    speaker: &str,
    timestamp: Option<&str>,
    actions: Vec<El>,
    reveal_actions: bool,
) -> El {
    message_header_with_status(is_user, speaker, timestamp, None, actions, reveal_actions)
}

pub fn message_header_with_status(
    is_user: bool,
    speaker: &str,
    timestamp: Option<&str>,
    status: Option<El>,
    actions: Vec<El>,
    reveal_actions: bool,
) -> El {
    let t = tokens(dark());
    let (glyph, accent) = if is_user {
        (&timeline_icons::USER, t.color("message-user-border"))
    } else {
        (&timeline_icons::BOT, t.color("message-assistant-border"))
    };
    let speaker_size = t.number("font-size-sm").px();
    let speaker_style = TextStyle::new(speaker_size, t.number("font-weight-semibold").px())
        .lh((speaker_size * t.number("line-height-tight").px()).ceil());
    let timestamp_style = TextStyle::new(TIMESTAMP_FONT_SIZE, t.number("font-weight-regular").px())
        .lh((TIMESTAMP_FONT_SIZE * t.number("line-height-tight").px()).ceil());
    let speaker_group = row()
        .items_center()
        .shrink()
        .min_w(0.0)
        .gap(t.space(Space::Xxs).px())
        .child(icon(glyph, SPEAKER_ICON_SIZE).color(accent).a11y_hidden())
        .child(text(speaker).font(speaker_style).color(accent).truncate());
    let left = row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .child(speaker_group)
        .children(timestamp.map(|stamp| {
            text(stamp)
                .font(timestamp_style)
                .color(t.color("text-muted"))
                .shrink()
                .min_w(0.0)
                .truncate()
        }));
    row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(t.space(Space::Sm).px())
        .child(left)
        .children(status)
        .children((!actions.is_empty()).then(|| hover_actions(actions, reveal_actions)))
}

/// Solid `.message-queued-badge`: the already-localized queue label on the primary accent.
pub fn queued_badge(label: &str) -> El {
    let t = tokens(dark());
    let size = t.number("font-size-xs").px();
    row()
        .center_y()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .radius(t.length(Length::ChipRadius).px())
        .fill(t.color("accent-primary"))
        .child(
            text(label)
                .font(
                    TextStyle::new(size, t.number("font-weight-bold").px())
                        .lh(size)
                        .tracking(size * 0.025),
                )
                .color(t.color("text-inverted")),
        )
}

pub fn message_action_error(label: &str) -> El {
    text(label)
        .text_role(TextRole::Small)
        .color(tokens(dark()).color("status-error"))
        .wrap()
        .role("alert")
}

/// Message stream block matching Solid `.message-stream-block` (1px vertical gap + bottom hairline
/// separating consecutive messages, including consecutive assistant messages — BA58).
pub fn message_block(key: String) -> El {
    let t = tokens(dark());
    col()
        .key(key)
        .w_full()
        .gap(1.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .border_layout()
}

pub fn message_card(key: String, is_user: bool, header: El) -> El {
    let t = tokens(dark());
    let (bg, accent) = if is_user {
        ("message-user-bg", "message-user-border")
    } else {
        ("message-assistant-bg", "message-assistant-border")
    };
    let card = col()
        .key(key)
        .w_full()
        .fill(t.color(bg))
        .border_sides([0.0, 0.0, 0.0, 1.0], t.color(accent))
        .border_layout()
        .box_shadow(rune::Shadow {
            y: -1.0,
            color: t.color("border-base"),
            inset: true,
            ..Default::default()
        })
        .gap(t.space(Space::Sm).px())
        .hover_group();
    let card = if is_user {
        card.padding(t.space(Space::Md).px())
    } else {
        card.py(9.6).pl(10.4).pr(t.space(Space::Md).px())
    };
    card.child(header)
}

/// Assistant content segment matching Solid `.message-item-base.assistant-message`, with an
/// optional speaker header (rendered on the first content segment of an assistant message).
pub fn assistant_content_card(header: Option<El>) -> El {
    let t = tokens(dark());
    col()
        .w_full()
        .fill(t.color("message-assistant-bg"))
        .border_sides([0.0, 0.0, 0.0, 1.0], t.color("message-assistant-border"))
        .border_layout()
        .gap(t.space(Space::Sm).px())
        .py(9.6)
        .pl(10.4)
        .pr(t.space(Space::Md).px())
        .hover_group()
        .children(header)
}

/// System context message card matching Solid `system-message.tsx`:
/// bordered `surface-secondary` section with chevron, Info icon, `System` label,
/// optional truncated description, and top-bordered `surface-inset` body when expanded.
pub fn system_card<S: 'static>(
    key: String,
    label: &str,
    description: Option<&str>,
    expanded: bool,
    press: impl Fn(&mut S) + 'static,
    body: Option<El>,
) -> El {
    let t = tokens(dark());
    let (outline, _) = focus_outline();
    let size = t.number("font-size-xs").px();
    let lh = (size * t.number("line-height-tight").px()).ceil();
    let label_font = TextStyle::new(size, t.number("font-weight-medium").px()).lh(lh);
    let desc_font = TextStyle::new(size, t.number("font-weight-regular").px()).lh(lh);
    let fg = t.color("text-secondary");
    let action = Rc::new(move |s: &mut S, _: &mut Tx| press(s));
    let on_press = action.clone();
    let toggle = row()
        .key(format!("toggle-{key}"))
        .w_full()
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Sm).px())
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .role("button")
        .expanded(expanded)
        .focusable(true)
        .hover(t.color("message-part-hover"))
        .focus_ring(outline, -outline, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(layout::enter_action(action))
        .child(chevron(expanded))
        .child(
            icon(&timeline_icons::INFO, SPEAKER_ICON_SIZE)
                .color(fg)
                .a11y_hidden(),
        )
        .child(text(label).font(label_font).color(fg).nowrap())
        .children(description.map(|desc| {
            text(desc)
                .font(desc_font)
                .color(fg)
                .min_w(0.0)
                .grow(1.0)
                .truncate()
        }));
    let card = col()
        .key(key)
        .w_full()
        .role("region")
        .label(label)
        .fill(t.color("surface-secondary"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(toggle);
    if let Some(body) = body {
        card.child(
            col()
                .w_full()
                .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base"))
                .border_layout()
                .fill(t.color("surface-inset"))
                .pad(Space::Md)
                .child(body),
        )
    } else {
        card
    }
}

pub fn scroll_button<S: 'static>(
    key: &'static str,
    label: &str,
    up: bool,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = dark();
    let t = tokens(dark);
    let (outline, offset) = focus_outline();
    let glyph = if up { &shell_icons::UP } else { &ARROW_DOWN };
    let action = Rc::new(press);
    let on_press = action.clone();
    let button = crate::kit(dark)
        .elevate(
            row()
                .key(key)
                .size(SCROLL_BUTTON_SIZE, SCROLL_BUTTON_SIZE)
                .center()
                .radius(SCROLL_BUTTON_RADIUS)
                // BA76: match Solid `.message-scroll-button` (`background-color: transparent`) so
                // transcript text remains readable through the floating circular buttons.
                .fill(rune::Color::TRANSPARENT)
                .border(1.0, t.color("border-base"))
                .hover(t.color("surface-hover"))
                .focus_ring(outline, offset, t.color("focus-ring-color"))
                .role("button")
                .label(label)
                .help(label)
                .disabled(disabled)
                .focusable(!disabled)
                .motion(rune::Spring::NONE)
                .child(
                    icon(glyph, SCROLL_ICON_SIZE)
                        .color(t.color(if disabled {
                            "text-muted"
                        } else {
                            "accent-primary"
                        }))
                        .motion(rune::Spring::NONE)
                        .a11y_hidden(),
                ),
            &t.shadows("scroll-elevation-shadow"),
        )
        .motion(rune::Spring::NONE);
    if disabled {
        button
    } else {
        button
            .on_press_tx(move |s, tx| on_press(s, tx))
            .on_key(layout::enter_action(action))
    }
}

pub fn scroll_controls(_locale: &str, oldest: Option<El>, latest: Option<El>) -> Option<El> {
    if oldest.is_none() && latest.is_none() {
        return None;
    }
    let t = tokens(dark());
    let bottom_inset = t.space(Space::Xxs).px();
    Some(
        row()
            .key("transcript-scroll-controls-slot")
            .pin(Some(0.0), None, Some(0.0), Some(bottom_inset))
            .justify_center()
            .motion(rune::Spring::NONE)
            .child(
                row()
                    .key("transcript-scroll-controls")
                    .items_center()
                    .gap(t.space(Space::Xs).px())
                    .motion(rune::Spring::NONE)
                    .children(oldest)
                    .children(latest)
                    .raise(),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn tool_header_and_scroll_controls_pin_bottom_center() {
        fn build(locale: &'static str) -> Runtime<&'static str> {
            Runtime::new(
                locale,
                |locale, _| {
                    let controls = scroll_controls(
                        locale,
                        Some(scroll_button(
                            "oldest",
                            "First",
                            true,
                            false,
                            |_: &mut &'static str, _| {},
                        )),
                        Some(scroll_button(
                            "latest",
                            "Latest",
                            false,
                            false,
                            |_: &mut &'static str, _| {},
                        )),
                    );
                    let card = tool_card(
                        tool_header(
                            "toggle-tool-1".into(),
                            "Read",
                            Some("src/lib.rs"),
                            true,
                            tool_status(ToolStatus::Completed, "Completed"),
                            vec![
                                arguments_button(
                                    "Show arguments",
                                    Some(false),
                                    |_: &mut &'static str| {},
                                )
                                .key("toggle-tool-1-tool_input"),
                            ],
                            false,
                            |_: &mut &'static str| {},
                        ),
                        Some(code_block_frame(
                            Some("RUST"),
                            vec![
                                wrap_button("Wrap", false, false, |_: &mut &'static str| {})
                                    .key("wrap-1"),
                            ],
                            text("fn main() {}"),
                        )),
                        None,
                    );
                    crate::timeline::transcript_lane_with_controls(
                        col().w_full().grow(1.0).child(card),
                        controls,
                    )
                    .w(600.0)
                    .h(400.0)
                },
                (600.0, 400.0),
                Env::new(true, 1.0),
            )
        }

        let mut ltr = build("en");
        ltr.frame(0.016);
        let (x_ltr, y_ltr) = ltr.find("transcript-scroll-controls").unwrap();
        assert!(
            (x_ltr - 300.0).abs() < 20.0,
            "LTR controls horizontally centered (x={x_ltr})"
        );
        assert!(y_ltr > 300.0, "LTR controls near bottom (y={y_ltr})");
        assert!(ltr.find("toggle-tool-1-tool_input").is_some());

        let mut rtl = build("he");
        rtl.frame(0.016);
        let (x_rtl, y_rtl) = rtl.find("transcript-scroll-controls").unwrap();
        assert!(
            (x_rtl - 300.0).abs() < 20.0,
            "RTL controls horizontally centered (x={x_rtl})"
        );
        assert!(y_rtl > 300.0, "RTL controls near bottom (y={y_rtl})");

        // BA76: floating scroll buttons keep a transparent rest fill so transcript prose shows
        // through them, matching Solid `.message-scroll-button`.
        for is_dark in [false, true] {
            let mut rt = Runtime::new(
                "en",
                |locale, _| {
                    let controls = scroll_controls(
                        locale,
                        Some(scroll_button(
                            "oldest",
                            "First",
                            true,
                            false,
                            |_: &mut &'static str, _| {},
                        )),
                        Some(scroll_button(
                            "latest",
                            "Latest",
                            false,
                            false,
                            |_: &mut &'static str, _| {},
                        )),
                    );
                    crate::timeline::transcript_lane_with_controls(
                        col().w_full().grow(1.0),
                        controls,
                    )
                    .w(400.0)
                    .h(300.0)
                },
                (400.0, 300.0),
                Env::new(is_dark, 1.0),
            );
            rt.frame(0.016);
            for key in ["oldest", "latest"] {
                let btn = rt
                    .elements()
                    .into_iter()
                    .find(|el| el.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("{key} scroll button mounted"));
                assert_eq!(
                    btn.fill.a, 0.0,
                    "BA76: {key} scroll button must be translucent/transparent (dark={is_dark}): {:?}",
                    btn.fill
                );
                assert!(
                    btn.border_color.is_some(),
                    "BA76: {key} scroll button keeps its outline border (dark={is_dark})"
                );
                assert_eq!(
                    btn.radius, SCROLL_BUTTON_RADIUS,
                    "BA76: {key} scroll button stays circular"
                );
            }
        }
    }

    #[test]
    fn reasoning_typography_is_mono_xs_and_header_actions_reveal_on_hover() {
        let style = reasoning_text_style();
        let t = tokens(dark());
        let expected_size = t.number("font-size-xs").px();
        let expected_lh = (expected_size * t.number("line-height-tight").px()).ceil();
        let expected = TextStyle::new(expected_size, t.number("font-weight-regular").px())
            .lh(expected_lh)
            .mono();
        assert_eq!(style.size, expected_size);
        assert_eq!(style.line_height, expected_lh);
        assert_eq!(style.family, expected.family);
        assert_ne!(
            style.family,
            TextStyle::new(expected_size, t.number("font-weight-regular").px()).family
        );

        let mut rt = Runtime::new(
            false,
            |reveal, _| {
                reasoning_card(
                    reasoning_header(
                        "toggle-r1".into(),
                        "Thinking",
                        part_header_title(text("Thoughts")),
                        Some("Build • Fable 5.2 • high"),
                        vec![
                            copy_action("Copy", |_: &mut bool, _| {}).key("copy-r1"),
                            delete_button("Delete", false, false, |_: &mut bool| {})
                                .key("delete-r1"),
                        ],
                        *reveal,
                        false,
                        false,
                        |_: &mut bool| {},
                    ),
                    None,
                )
            },
            (720.0, 120.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.pointer_move(710.0, 110.0);
        rt.frame(0.016);
        let actions_opacity = |rt: &Runtime<bool>| {
            let elements = rt.elements();
            let copy = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("copy-r1"))
                .expect("copy action mounted");
            let parent_path = copy.path.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
            elements
                .iter()
                .find(|el| el.path == parent_path)
                .expect("actions wrapper")
                .opacity
        };
        assert_eq!(
            actions_opacity(&rt),
            0.0,
            "reasoning actions hidden at rest"
        );

        let toggle = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("toggle-r1"))
            .expect("reasoning toggle");
        assert!(
            toggle.rect[3] <= 40.0,
            "single reasoning line must stay compact: {:?}",
            toggle.rect
        );
        rt.pointer_move(toggle.rect[0] + 16.0, toggle.rect[1] + toggle.rect[3] / 2.0);
        rt.frame(0.016);
        assert_eq!(
            actions_opacity(&rt),
            1.0,
            "hovering reasoning header must reveal actions"
        );
        rt.update(|reveal, _| *reveal = true);
        rt.pointer_move(710.0, 110.0);
        rt.frame(0.016);
        assert_eq!(
            actions_opacity(&rt),
            1.0,
            "reveal_actions=true keeps actions visible without hover"
        );
    }

    #[test]
    fn ba58_consecutive_assistant_blocks_and_user_cards_draw_horizontal_separators() {
        for dark in [false, true] {
            let mut rt = Runtime::new(
                dark,
                |&dark, _| {
                    layout::with_appearance(dark, || {
                        col()
                            .w_full()
                            .child(message_card(
                                "msg-user".into(),
                                true,
                                message_header(true, "You", None, Vec::new(), false),
                            ))
                            .child(
                                message_block("msg-a1".into()).child(
                                    assistant_content_card(Some(message_header(
                                        false,
                                        "Assistant",
                                        None,
                                        Vec::new(),
                                        false,
                                    )))
                                    .child(text("First assistant reply")),
                                ),
                            )
                            .child(
                                message_block("msg-a2".into()).child(
                                    assistant_content_card(Some(message_header(
                                        false,
                                        "Assistant",
                                        None,
                                        Vec::new(),
                                        false,
                                    )))
                                    .child(text("Second consecutive assistant reply")),
                                ),
                            )
                    })
                },
                (640.0, 320.0),
                Env::new(dark, 1.0),
            );
            rt.frame(0.0);
            let elements = rt.elements();
            let t = tokens(dark);
            for key in ["msg-a1", "msg-a2"] {
                let block = elements
                    .iter()
                    .find(|el| el.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("missing {key}"));
                assert_eq!(
                    block.border_color,
                    Some(t.color("border-base")),
                    "BA58: assistant block {key} must draw horizontal separator border (dark={dark})"
                );
            }
            let user = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("msg-user"))
                .expect("user card");
            assert_eq!(
                user.border_color,
                Some(t.color("message-user-border")),
                "user message card must preserve left accent border (dark={dark})"
            );
            assert!(
                rt.instances.iter().any(|inst| inst.params[1] == 3.0),
                "BA58: user message card must emit inset bottom separator hairline shadow (dark={dark})"
            );
        }
    }

    #[test]
    fn reasoning_group_fills_assistant_surface_and_system_text_uses_secondary_mono() {
        for dark in [false, true] {
            let mut rt = Runtime::new(
                (),
                |_, cx| {
                    layout::render(cx, |_| {
                        technical_group(
                            Some(reasoning_header(
                                "toggle-r-group".into(),
                                "Thinking",
                                part_header_title(text("Thoughts")),
                                None,
                                Vec::new(),
                                false,
                                true,
                                false,
                                |_: &mut ()| {},
                            )),
                            Some(reasoning_group_parts(false).child(reasoning_card(
                                reasoning_header(
                                    "toggle-r-border".into(),
                                    "Thinking",
                                    part_header_title(text("Step 1")),
                                    None,
                                    Vec::new(),
                                    false,
                                    true,
                                    false,
                                    |_: &mut ()| {},
                                ),
                                Some(reasoning_text(text("Body 1"))),
                            ))),
                        )
                        .key("tech-group")
                    })
                },
                (640.0, 240.0),
                Env::new(dark, 1.0),
            );
            rt.frame(0.0);
            let t = tokens(dark);
            let elements = rt.elements();
            let group = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("tech-group"))
                .expect("technical group container");
            assert_eq!(
                group.fill,
                t.color("message-assistant-bg"),
                "technical group must fill assistant surface to avoid dark canvas gutters (dark={dark})"
            );
            let body_box = elements
                .iter()
                .find(|el| el.fill == t.color("surface-code"))
                .expect("expanded reasoning body box");
            assert_eq!(
                body_box.border_color,
                Some(t.color("border-strong")),
                "expanded reasoning body must match Solid border-strong (dark={dark})"
            );
            let mut sys_rt = Runtime::new(
                (),
                |_, cx| layout::render(cx, |_| system_text(text("Policy line"))),
                (400.0, 100.0),
                Env::new(dark, 1.0),
            );
            sys_rt.frame(0.0);
            let sys_node = sys_rt
                .elements()
                .into_iter()
                .find(|el| el.text.as_deref() == Some("Policy line"))
                .expect("system text element");
            assert_eq!(sys_node.text_color, Some(t.color("text-secondary")));
        }
    }

    #[test]
    fn error_dialog_renders_alertdialog_and_dismisses_on_ok_enter_and_escape() {
        for mode in ["click", "enter", "escape"] {
            let mut rt = Runtime::new(
                true,
                |open, cx| {
                    layout::render(cx, |_| {
                        if *open {
                            error_dialog(
                                "Removal failed",
                                "Failed to remove tools and reasoning",
                                "OK",
                                |open: &mut bool, _| *open = false,
                            )
                        } else {
                            col()
                        }
                    })
                },
                (640.0, 480.0),
                Env::new(true, 1.0),
            );
            rt.frame(0.0);
            let elements = rt.elements();
            assert!(elements.iter().any(|el| el.role == "alertdialog"));
            assert!(elements.iter().any(|el| {
                el.role == "alert"
                    && el.text.as_deref() == Some("Failed to remove tools and reasoning")
            }));
            match mode {
                "click" => {
                    let (x, y) = rt.find("message-action-error-ok").expect("OK button");
                    rt.pointer_down(x, y);
                    rt.pointer_up(x, y);
                }
                "enter" => {
                    rt.key(rune::Key::Enter.into());
                }
                "escape" => {
                    rt.key(rune::Key::Escape.into());
                }
                _ => unreachable!(),
            }
            rt.frame(0.016);
            assert!(!rt.state, "error_dialog must dismiss on {mode}");
        }
    }
}
