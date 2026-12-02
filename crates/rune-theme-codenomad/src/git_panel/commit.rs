use super::bordered_control;
use crate::{
    Space, TextRole,
    layout::{Layout, dark},
    tokens,
};
use rune::{El, Tx, col, icon, row, text};
use std::rc::Rc;

pub const DISCARD_DIALOG: &str = "git-discard-dialog";
pub const DISCARD_CANCEL: &str = "git-discard-cancel";
pub const DISCARD_CONFIRM: &str = "git-discard-confirm";

pub fn commit_box() -> El {
    let t = tokens(dark());
    let border = t.metric("gitContext", "borderBottomWidth").px();
    col()
        .full_width()
        .pad(Space::Sm)
        .separate(Space::Sm)
        .border_sides([0.0, 0.0, border, 0.0], t.color("border-base"))
        .border_layout()
}

pub fn commit_input<S: 'static>(
    draft: &rune::edit::TextEdit,
    label: &str,
    edit: impl for<'a> Fn(&'a mut S) -> &'a mut rune::edit::TextEdit + 'static,
    submit_label: &str,
    submit_disabled: bool,
    submit: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = dark();
    let t = tokens(dark);
    let mut btn_kit = crate::kit(dark).clone();
    btn_kit.c.bg_button_neutral = t.color("surface-canvas");
    btn_kit.c.hover = t.color("surface-hover");
    btn_kit.c.pressed = t.color("surface-hover");
    let submit_btn = bordered_control(
        rune_kit::Button::new(submit_label)
            .variant(rune_kit::ButtonVariant::Neutral)
            .control_size(rune_kit::ControlSize::Small)
            .disabled(submit_disabled)
            .on_press_tx(submit)
            .build(&btn_kit),
    )
    .key("git-commit");
    let mut area_kit = crate::field_kit(dark).clone();
    area_kit.metrics.text_area = Some(rune_kit::TextAreaMetrics {
        style: t.text(TextRole::Label),
        padding: t.space(Space::Xs).px(),
    });
    bordered_control(
        crate::layout::textarea(draft)
            .label(label)
            .placeholder(label)
            .auto_grow(1, 6)
            .on_edit(edit)
            .trailing(submit_btn)
            .build(&area_kit),
    )
    .key("git-commit-message")
}

pub fn amend_toggle<S: 'static>(
    label: impl Into<String>,
    checked: bool,
    disabled: bool,
    toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let is_dark = dark();
    let t = tokens(is_dark);
    let k = crate::kit(is_dark);
    let border = t.metric("gitContext", "borderBottomWidth").px();
    let focus_width = t.metric("windowIconFocus", "outlineWidth").px();
    let label = label.into();
    let (box_fill, box_border) = if disabled {
        (t.color("surface-inset"), t.color("border-base"))
    } else if checked {
        (t.color("accent-primary"), t.color("accent-primary"))
    } else {
        (t.color("surface-control"), t.color("border-base"))
    };
    let indicator = rune::el()
        .size(14.0, 14.0)
        .center()
        .radius(0.0)
        .fill(box_fill)
        .border(border, box_border)
        .border_layout()
        .child(
            icon(k.glyph.check, 10.0)
                .color(t.color("text-on-accent"))
                .opacity(if checked { 1.0 } else { 0.0 }),
        )
        .a11y_hidden();
    let text_color = if disabled {
        t.color("text-muted")
    } else if checked {
        t.color("text-primary")
    } else {
        t.color("text-secondary")
    };
    let mut control = row()
        .full_width()
        .items_center()
        .px(t.space(Space::Xs).px())
        .py(t.space(Space::Xs).px())
        .gap(t.space(Space::Sm).px())
        .role("checkbox")
        .label(label.clone())
        .checked(checked)
        .focusable(!disabled)
        .disabled(disabled)
        .focus_ring(focus_width, -focus_width, t.color("focus-ring-color"))
        .child(indicator)
        .child(
            text(label)
                .text_role(TextRole::Small)
                .color(text_color)
                .truncate()
                .remaining()
                .shrink()
                .min_w(0.0)
                .content_direction()
                .a11y_hidden(),
        );
    if disabled {
        control.opacity(0.55)
    } else {
        let toggle = Rc::new(toggle);
        let key_toggle = toggle.clone();
        control = control
            .hover(t.color("surface-hover"))
            .on_press_tx(move |s, tx| toggle(s, tx))
            .on_key(move |s: &mut S, key, tx| {
                let activate = key.key == rune::Key::Enter
                    || matches!(&key.key, rune::Key::Text(ch) if ch == " ");
                if !activate || key.mods != rune::Mods::default() {
                    return false;
                }
                if !tx.key_repeat() {
                    key_toggle(s, tx);
                }
                true
            });
        control
    }
}

#[allow(clippy::too_many_arguments)]
pub fn discard_confirmation<S: 'static>(
    title: &str,
    message: &str,
    scope: &str,
    paths: &[String],
    cancel_label: &str,
    confirm_label: &str,
    busy: bool,
    confirm_disabled: bool,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    const MAX_VISIBLE_PATHS: usize = 8;
    let is_dark = dark();
    let t = tokens(is_dark);
    let k = crate::kit(is_dark);
    let border = t.metric("gitContext", "borderBottomWidth").px();
    let on_cancel = Rc::new(on_cancel);
    let cancel_press = on_cancel.clone();
    let esc_cancel = on_cancel.clone();
    let dismiss_cancel = on_cancel;
    let on_confirm = Rc::new(on_confirm);
    let confirm_press = on_confirm.clone();
    let cancel_btn = crate::layout::button_tx(cancel_label, busy, move |s, tx| cancel_press(s, tx))
        .key(DISCARD_CANCEL)
        .autofocus();
    let disable_confirm = busy || confirm_disabled;
    let confirm_btn = {
        let btn = rune_kit::Button::new(confirm_label)
            .variant(rune_kit::ButtonVariant::Danger)
            .disabled(disable_confirm)
            .on_press_tx(move |s, tx| confirm_press(s, tx))
            .build(&k)
            .key(DISCARD_CONFIRM);
        if disable_confirm {
            btn
        } else {
            btn.on_key(crate::layout::enter_action(on_confirm))
        }
    };
    let small = t.text(TextRole::Small);
    let mut path_list = col()
        .full_width()
        .pad(Space::Sm)
        .separate(Space::Xs)
        .fill(t.color("surface-inset"))
        .border(border, t.color("border-base"))
        .border_layout()
        .child(
            text(scope)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .truncate()
                .content_direction(),
        );
    for path in paths.iter().take(MAX_VISIBLE_PATHS) {
        path_list = path_list.child(
            text(path)
                .font(small.mono())
                .color(t.color("text-primary"))
                .truncate()
                .literal_direction(),
        );
    }
    if paths.len() > MAX_VISIBLE_PATHS {
        path_list = path_list.child(
            text(format!("+{}", paths.len() - MAX_VISIBLE_PATHS))
                .font(small.mono())
                .color(t.color("text-muted")),
        );
    }
    let header = row()
        .full_width()
        .center_y()
        .pad(Space::Sm)
        .border_sides([0.0, 0.0, border, 0.0], t.color("border-base"))
        .border_layout()
        .child(
            text(title)
                .text_role(TextRole::Label)
                .color(t.color("text-primary"))
                .role("heading")
                .truncate(),
        );
    let body = col()
        .full_width()
        .pad(Space::Md)
        .separate(Space::Md)
        .child(
            text(message)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap(),
        )
        .child(path_list)
        .child(
            row()
                .full_width()
                .flex_wrap()
                .justify_end()
                .separate(Space::Sm)
                .child(cancel_btn)
                .child(confirm_btn),
        );
    let card = col()
        .key(DISCARD_DIALOG)
        .role("alertdialog")
        .label(title)
        .full_width()
        .max_w(420.0)
        .fill(t.color("surface-overlay"))
        .border(border, t.color("border-base"))
        .border_layout()
        .child(header)
        .child(body)
        .on_key(move |s: &mut S, key, tx| {
            if key.key == rune::Key::Escape && key.mods == rune::Mods::default() {
                if !tx.key_repeat() && !busy {
                    esc_cancel(s, tx);
                }
                return true;
            }
            if key.key == rune::Key::Enter && key.mods == rune::Mods::default() {
                // Reflex Enter on the dialog never discards unless Confirm itself handled it.
                return true;
            }
            false
        })
        .modal_tx(true, move |s, tx| {
            if !busy {
                dismiss_cancel(s, tx);
            }
        });
    col()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .pad(Space::Sm)
        .fill(t.color("overlay-scrim"))
        .child(card)
        .raise()
}
