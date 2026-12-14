use super::FORM_FOCUS_ANCHOR;
use crate::{
    Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{El, row, text};

pub fn clear_choice_button<S: 'static>(
    key: &str,
    text_label: &str,
    accessible_label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let fill = t.color("surface-control");
    let hover = t.color("surface-hover");
    let border = if disabled {
        t.color("border-muted")
    } else {
        t.color("border-base")
    };
    let label_color = if disabled {
        t.color("text-muted")
    } else {
        t.color("text-primary")
    };
    let mut button = row()
        .key(key.to_string())
        .role("button")
        .label(accessible_label)
        .focusable(!disabled)
        .disabled(disabled)
        .focus_return(FORM_FOCUS_ANCHOR)
        .self_start()
        .min_h(t.metric("button", "minHeight").px())
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .center()
        .radius(0.0)
        .fill(fill)
        .border(1.0, border)
        .focus_ring(2.0, -4.0, t.color("focus-ring-color"))
        .focus_ring_radius(0.0)
        .child(
            text(text_label)
                .key("label")
                .text_role(TextRole::Button)
                .color(label_color)
                .wrap_anywhere()
                .a11y_hidden(),
        );
    if !disabled {
        let action = std::rc::Rc::new(press);
        let click = action.clone();
        button = button
            .hover(hover)
            .on_press(move |s: &mut S, tx: &mut rune::Tx| click(s, tx))
            .on_key(crate::primitives::enter_or_space_action(action));
    }
    button
}

pub fn actions_row(actions: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    crate::button::modal_footer(actions)
        .pt(t.space(Space::Sm).px())
        .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base"))
        .border_layout()
}

pub fn form_actions_row(cancel: El, submit: El) -> El {
    actions_row([cancel, submit])
}

/// Primary submit action button for interruption forms, built through the shared themed
/// `Button::primary` matrix.
pub fn primary_button<S: 'static>(
    key: &str,
    label: &str,
    disabled: bool,
    on_press: impl Fn(&mut S) + 'static,
) -> El {
    primary_button_tx(key, label, disabled, move |s, _| on_press(s))
}

pub fn primary_button_tx<S: 'static>(
    key: &str,
    label: &str,
    disabled: bool,
    on_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    crate::button::Button::primary(label)
        .disabled(disabled)
        .key(key)
        .on_press_tx(on_press)
        .build()
}
