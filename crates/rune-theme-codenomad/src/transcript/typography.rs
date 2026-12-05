use crate::{Space, layout::dark, tokens};
use rune::{El, Span, TextStyle, rich, row, text};

const CHEVRON_SIZE: f32 = 12.0;
pub(super) const TIMESTAMP_FONT_SIZE: f32 = 11.0;
pub(super) const HEADER_BAR_MIN_HEIGHT: f32 = 26.0;

pub(super) fn focus_outline() -> (f32, f32) {
    let t = tokens(dark());
    (
        t.metric("windowIconFocus", "outlineWidth").px(),
        t.metric("windowIconFocus", "outlineOffset").px(),
    )
}

pub(super) fn header_type_font() -> TextStyle {
    let t = tokens(dark());
    let size = t.number("font-size-sm").px();
    let weight = t.number("font-weight-medium").px();
    let lh = (size * t.number("line-height-tight").px()).ceil();
    TextStyle::new(size, weight).lh(lh)
}

pub(super) fn header_title_font() -> TextStyle {
    let t = tokens(dark());
    let size = t.number("font-size-sm").px();
    let weight = t.number("font-weight-regular").px();
    let lh = (size * t.number("line-height-tight").px()).ceil();
    TextStyle::new(size, weight).lh(lh)
}

pub(super) fn duration_font() -> TextStyle {
    let t = tokens(dark());
    let weight = t.number("font-weight-regular").px();
    let lh = (TIMESTAMP_FONT_SIZE * t.number("line-height-tight").px()).ceil();
    TextStyle::new(TIMESTAMP_FONT_SIZE, weight).lh(lh)
}

pub(super) fn header_mono() -> TextStyle {
    let t = tokens(dark());
    let size = t.number("font-size-xs").px().max(13.0);
    let weight = t.number("font-weight-regular").px();
    let lh = (size * t.number("line-height-tight").px()).ceil();
    TextStyle::new(size, weight).lh(lh).mono()
}

pub(super) fn header_label_font() -> TextStyle {
    let t = tokens(dark());
    let size = t.number("font-size-xs").px();
    let weight = t.number("font-weight-medium").px();
    let lh = (size * t.number("line-height-tight").px()).ceil();
    TextStyle::new(size, weight).lh(lh)
}

pub(super) fn reasoning_model_font() -> TextStyle {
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

pub(super) fn hover_actions(actions: Vec<El>, reveal: bool) -> El {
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

pub(super) fn chevron(expanded: bool) -> El {
    let t = tokens(dark());
    crate::disclosure::chevron_rtl(expanded, CHEVRON_SIZE).color(t.color("text-secondary"))
}
