//! Theme primitives for the one-time Mission editor, Compare report and Playbook reader.
use crate::{
    Space, TextRole,
    card::{Card, CardPadding},
    layout::{Layout, dark},
    section_header::{HeaderScale, SectionHeader, heading_style},
    tokens,
    window_frame::{HeaderSurface, UtilityHeader},
};
use rune::{El, TextStyle, col, text};

/// Framed panel card for the one-time Mission create/edit form.
pub fn editor_card(title: &str, close_button: El) -> El {
    let is_dark = dark();
    let header = UtilityHeader::new(title)
        .surface(HeaderSurface::Secondary)
        .title_style(heading_style(HeaderScale::Compact, false, is_dark))
        .pad_xy(Space::Sm, Space::Xs)
        .separate(Space::Xs)
        .close_control(close_button)
        .build_for(is_dark);
    Card::overlay()
        .pad_style(CardPadding::None)
        .no_gap()
        .child(header)
        .build_for(is_dark)
}

/// Inner padded body for the one-time Mission editor card.
pub fn editor_body() -> El {
    let t = tokens(dark());
    col()
        .full_width()
        .min_w(0.0)
        .pad(Space::Sm)
        .separate(Space::Sm)
        .fill(t.color("surface-overlay"))
}

/// Truncated single-line small label filling remaining space inside an inline action row.
pub fn truncated_small(label: &str) -> El {
    text(label)
        .text_role(TextRole::Small)
        .truncate()
        .remaining()
        .min_w(0.0)
}

/// Compare mission verdict card (`MissionComparisonVerdict` parity).
pub fn compare_verdict_card(heading: &str, verdict_text: &str, model_a: &str, model_b: &str) -> El {
    let t = tokens(dark());
    let models_line = format!("A: {model_a} · B: {model_b}");
    Card::inset()
        .pad_style(CardPadding::Compact)
        .separate(Space::Xs)
        .role("region")
        .label(heading)
        .child(
            SectionHeader::new(heading)
                .scale(HeaderScale::Compact)
                .wrap_row(false)
                .build(),
        )
        .child(
            text(verdict_text)
                .text_role(TextRole::Body)
                .color(t.color("accent-primary"))
                .wrap_anywhere(),
        )
        .child(
            text(models_line)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap_anywhere(),
        )
        .build()
}

/// Section container for Playbook steps, roles, and folded English instructions.
pub fn playbook_section(heading: &str) -> El {
    Card::inset()
        .pad_style(CardPadding::Compact)
        .separate(Space::Xs)
        .role("region")
        .label(heading)
        .child(
            SectionHeader::new(heading)
                .scale(HeaderScale::Compact)
                .wrap_row(false)
                .build(),
        )
        .build()
}

/// Role name + English purpose row inside the Playbook reader.
pub fn playbook_role_row(role_title: &str, purpose: &str) -> El {
    let t = tokens(dark());
    let title_size = t.number("font-size-xs").px();
    let title_style = TextStyle::new(title_size, t.number("font-weight-semibold").px())
        .lh(title_size * t.number("line-height-normal").px());
    col()
        .full_width()
        .min_w(0.0)
        .separate(Space::Xs)
        .child(
            text(role_title)
                .font(title_style)
                .color(t.color("text-primary"))
                .wrap_anywhere(),
        )
        .child(
            text(purpose)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap_anywhere(),
        )
}

/// Subtle uppercase field label for editor form sections.
pub fn editor_field_label(label: &str) -> El {
    let t = tokens(dark());
    let size = t.number("font-size-xs").px();
    let style = TextStyle::new(size, t.number("font-weight-medium").px())
        .lh(size * t.number("line-height-tight").px());
    text(label)
        .font(style)
        .color(t.color("text-secondary"))
        .wrap_anywhere()
}

/// Clickable template/playbook chip button inside the Mission detail bar.
pub fn playbook_chip<S: 'static>(
    label: &str,
    tooltip: &str,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let size = t.number("font-size-xs").px();
    let style = TextStyle::new(size, t.number("font-weight-medium").px())
        .lh(size * t.number("line-height-tight").px());
    crate::chip::Chip::new(label)
        .tone(crate::chip::ChipTone::AccentOutline)
        .padding(t.space(Space::Xs).px(), t.space(Space::Xxs).px())
        .font(style)
        .help(tooltip)
        .build_button(tooltip, false, None, false, press)
}
