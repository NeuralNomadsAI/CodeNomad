use super::{
    FORM_FOCUS_ANCHOR,
    contrast::{
        card_fill, card_focus_ring_color, card_hover_fill, card_text_colors,
        checked_checkbox_colors, checked_radio_colors, disabled_indicator_colors,
        unchecked_indicator_colors,
    },
    non_empty,
};
use crate::{
    Space, TextRole,
    layout::{self, Layout},
    selection_controls::{
        IndicatorColors, checkbox_indicator_colored, radio_indicator_colored, wire_checkbox_card,
        wire_radio_card,
    },
    tokens,
};
use rune::{Color, El, col, row, text};

pub fn radio_group(
    key: &str,
    label: &str,
    description: Option<&str>,
    horizontal: bool,
    required: bool,
    invalid: bool,
    items: Vec<El>,
) -> El {
    let t = tokens(layout::dark());
    let mut group = if horizontal {
        row().flex_wrap().gap(t.space(Space::Sm).px())
    } else {
        col().gap(t.space(Space::Xs).px())
    }
    .key(key.to_string())
    .w_full()
    .role("radiogroup")
    .label(label)
    .required(required)
    .invalid(invalid)
    .focus_group();
    if let Some(desc) = non_empty(description) {
        group = group.description(desc);
    }
    group.children(items)
}

pub const OPTION_DESCRIPTION_INITIAL_CHARS: usize = 240;
pub const OPTION_DESCRIPTION_REVEAL_STEP: usize = 2_000;

/// Return `(shown_text, hidden_chars, next_reveal_chars)` for an option description so long
/// authored explanations never force megabytes of eager text layout or accessibility duplication.
pub fn option_description_window(desc: &str, reveal_steps: usize) -> (String, usize, usize) {
    let limit = OPTION_DESCRIPTION_INITIAL_CHARS
        .saturating_add(reveal_steps.saturating_mul(OPTION_DESCRIPTION_REVEAL_STEP));
    let mut chars = desc.chars();
    let prefix: String = chars.by_ref().take(limit).collect();
    let hidden = chars.count();
    if hidden == 0 {
        (prefix, 0, 0)
    } else {
        (
            format!("{prefix}…"),
            hidden,
            hidden.min(OPTION_DESCRIPTION_REVEAL_STEP),
        )
    }
}

fn join_a11y_description(visible: Option<&str>, note: Option<&str>) -> Option<String> {
    match (non_empty(visible), non_empty(note)) {
        (Some(a), Some(b)) => Some(format!("{a} · {b}")),
        (Some(a), None) => Some(a.to_string()),
        (None, Some(b)) => Some(b.to_string()),
        (None, None) => None,
    }
}

fn option_copy(label: &str, desc: Option<&str>, label_color: Color, desc_color: Color) -> El {
    let t = tokens(layout::dark());
    let mut copy = col()
        .key("copy")
        .shrink()
        .min_w(0.0)
        .gap(t.space(Space::Xxs).px())
        .child(
            text(label)
                .key("label")
                .text_role(TextRole::Button)
                .color(label_color)
                .wrap_anywhere(),
        )
        .a11y_hidden();
    if let Some(d) = desc {
        copy = copy.child(
            text(d)
                .key("description")
                .text_role(TextRole::Small)
                .color(desc_color)
                .wrap_anywhere(),
        );
    }
    copy
}

#[allow(clippy::too_many_arguments)]
fn option_card_visual(
    label: &str,
    desc: Option<&str>,
    selected: bool,
    disabled: bool,
    full_width: bool,
    indicator: El,
) -> El {
    let t = tokens(layout::dark());
    let card_fill = card_fill(t, selected, disabled);
    let hover_fill = card_hover_fill(t, card_fill);
    let card_border = if disabled {
        t.color("border-muted")
    } else if selected {
        t.color("accent-primary")
    } else {
        t.color("border-base")
    };
    let focus_color = card_focus_ring_color(t, selected, card_fill, hover_fill);
    let (label_color, desc_color) = card_text_colors(t, selected, disabled, card_fill, hover_fill);
    let mut item = row()
        .focus_return(FORM_FOCUS_ANCHOR)
        .min_h(t.metric("button", "minHeight").px())
        .padding(t.space(Space::Sm).px())
        .gap(t.space(Space::Sm).px())
        .radius(0.0)
        .fill(card_fill)
        .border(1.0, card_border)
        .focus_ring(2.0, -4.0, focus_color)
        .focus_ring_radius(0.0)
        .child(indicator)
        .child(option_copy(label, desc, label_color, desc_color));
    if desc.is_some() {
        item = item.items_start();
    } else {
        item = item.center_y();
    }
    if full_width {
        item = item.w_full();
    }
    if !disabled && !selected {
        item = item.hover(hover_fill);
    }
    item
}

#[allow(clippy::too_many_arguments)]
pub fn radio_option<S: 'static>(
    key: &str,
    label: &str,
    description: Option<&str>,
    a11y_note: Option<&str>,
    selected: bool,
    disabled: bool,
    full_width: bool,
    position: (usize, usize),
    press: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let desc = non_empty(description);
    let card_fill = card_fill(t, selected, disabled);
    let hover_fill = card_hover_fill(t, card_fill);
    let (fill, border, mark) = if disabled {
        disabled_indicator_colors(t, card_fill)
    } else if selected {
        checked_radio_colors(t, card_fill)
    } else {
        let (fill, border) = unchecked_indicator_colors(t, card_fill, hover_fill);
        (fill, border, border)
    };
    let indicator = radio_indicator_colored(selected, IndicatorColors { fill, border, mark });
    let visual = option_card_visual(label, desc, selected, disabled, full_width, indicator);
    wire_radio_card(
        visual,
        key.to_string(),
        label,
        join_a11y_description(desc, a11y_note),
        selected,
        disabled,
        position,
        press,
    )
}

pub fn checkbox_group(key: &str, label: &str, description: Option<&str>, items: Vec<El>) -> El {
    let t = tokens(layout::dark());
    let mut group = col()
        .key(key.to_string())
        .w_full()
        .gap(t.space(Space::Xs).px())
        .role("group")
        .label(label);
    if let Some(desc) = non_empty(description) {
        group = group.description(desc);
    }
    group.children(items)
}

#[allow(clippy::too_many_arguments)]
pub fn checkbox_option<S: 'static>(
    key: &str,
    label: &str,
    description: Option<&str>,
    a11y_note: Option<&str>,
    checked: bool,
    disabled: bool,
    invalid: bool,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let desc = non_empty(description);
    let card_fill = card_fill(t, checked, disabled);
    let hover_fill = card_hover_fill(t, card_fill);
    let (fill, border, mark) = if disabled {
        disabled_indicator_colors(t, card_fill)
    } else if checked {
        checked_checkbox_colors(t, card_fill)
    } else {
        let (fill, border) = unchecked_indicator_colors(t, card_fill, hover_fill);
        (fill, border, t.color("text-on-accent"))
    };
    let indicator =
        checkbox_indicator_colored(checked, false, IndicatorColors { fill, border, mark });
    let visual = option_card_visual(label, desc, checked, disabled, true, indicator);
    wire_checkbox_card(
        visual,
        key.to_string(),
        label,
        join_a11y_description(desc, a11y_note),
        checked,
        disabled,
        invalid,
        toggle,
    )
}
