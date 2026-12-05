//! Theme primitives for the one-time Mission editor, delete confirmation, Compare report,
//! and Playbook reader.
use crate::{
    Space, TextRole,
    layout::{Layout, dark},
    tokens,
};
use rune::{El, TextStyle, col, row, text};

/// Framed panel card for the one-time Mission create/edit form.
pub fn editor_card(title: &str, close_button: El) -> El {
    let t = tokens(dark());
    let title_size = t.number("font-size-sm").px();
    let title_style = TextStyle::new(title_size, t.number("font-weight-semibold").px())
        .lh(title_size * t.number("line-height-tight").px());
    let header = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .gap(t.space(Space::Xs).px())
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .child(
            text(title)
                .font(title_style)
                .color(t.color("text-primary"))
                .role("heading")
                .truncate()
                .remaining()
                .min_w(0.0),
        )
        .child(close_button);
    col()
        .full_width()
        .min_w(0.0)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .child(header)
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

pub fn followed_source_list() -> El {
    let t = tokens(dark());
    crate::git_panel::scroll()
        .h(4.0 * t.number("control-height").px())
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
}

/// Inline danger confirmation card for one-time Mission deletion (`mission.delete`).
pub fn delete_confirm_card(title: &str, mission_name: &str) -> El {
    let t = tokens(dark());
    let title_size = t.number("font-size-sm").px();
    let title_style = TextStyle::new(title_size, t.number("font-weight-semibold").px())
        .lh(title_size * t.number("line-height-tight").px());
    col()
        .full_width()
        .min_w(0.0)
        .pad(Space::Sm)
        .separate(Space::Xs)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-critical"))
        .child(
            text(title)
                .font(title_style)
                .color(t.color("status-error-fg"))
                .role("heading")
                .wrap_anywhere(),
        )
        .child(
            text(mission_name)
                .text_role(TextRole::Body)
                .color(t.color("text-primary"))
                .wrap_anywhere(),
        )
}

/// Compare mission verdict card (`MissionComparisonVerdict` parity).
pub fn compare_verdict_card(heading: &str, verdict_text: &str, model_a: &str, model_b: &str) -> El {
    let t = tokens(dark());
    let title_size = t.number("font-size-sm").px();
    let title_style = TextStyle::new(title_size, t.number("font-weight-semibold").px())
        .lh(title_size * t.number("line-height-tight").px());
    let models_line = format!("A: {model_a} · B: {model_b}");
    col()
        .full_width()
        .min_w(0.0)
        .pad(Space::Sm)
        .separate(Space::Xs)
        .fill(t.color("surface-inset"))
        .border(1.0, t.color("border-base"))
        .role("region")
        .label(heading)
        .child(
            text(heading)
                .font(title_style)
                .color(t.color("text-primary"))
                .role("heading"),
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
}

/// Section container for Playbook steps, roles, and folded English instructions.
pub fn playbook_section(heading: &str) -> El {
    let t = tokens(dark());
    let title_size = t.number("font-size-sm").px();
    let title_style = TextStyle::new(title_size, t.number("font-weight-semibold").px())
        .lh(title_size * t.number("line-height-tight").px());
    col()
        .full_width()
        .min_w(0.0)
        .pad(Space::Sm)
        .separate(Space::Xs)
        .fill(t.color("surface-inset"))
        .border(1.0, t.color("border-base"))
        .role("region")
        .label(heading)
        .child(
            text(heading)
                .font(title_style)
                .color(t.color("text-primary"))
                .role("heading"),
        )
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
    let action = std::rc::Rc::new(press);
    let on_press = action.clone();
    row()
        .center_y()
        .px(t.space(Space::Xs).px())
        .py(t.space(Space::Xxs).px())
        .radius(t.number("chip-radius").px())
        .fill(t.color("surface-inset"))
        .border(1.0, t.color("border-base"))
        .hover(t.color("surface-hover-overlay"))
        .role("button")
        .label(tooltip)
        .help(tooltip)
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(crate::layout::enter_action(action))
        .child(text(label).font(style).color(t.color("accent-primary")))
}

/// Multi-line text area with placeholder hint for Mission editor fields.
pub fn hinted_textarea(edit: &rune::edit::TextEdit, hint: &str) -> rune_kit::TextArea {
    crate::layout::textarea(edit)
        .placeholder(hint)
        .auto_grow(1, 6)
}
