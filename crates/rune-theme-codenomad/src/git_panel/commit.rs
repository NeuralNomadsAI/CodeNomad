use crate::{
    Space, TextRole,
    layout::{Layout, dark},
    tokens,
};
use rune::{El, Tx, col, row, text};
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

pub fn bulk_action_box() -> El {
    commit_box()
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
    let submit_btn = crate::button::Button::secondary(submit_label)
        .control_size(crate::button::ControlSize::Small)
        .surface(crate::button::ButtonSurface::Canvas)
        .disabled(submit_disabled)
        .key("git-commit")
        .on_press_tx(submit)
        .build();
    crate::layout::textarea(draft)
        .label(label)
        .placeholder(label)
        .auto_grow(1, 6)
        .scroll_bar_styled(crate::layout::scroll_bar_style())
        .on_edit(edit)
        .trailing(submit_btn)
        .build(&crate::field_kit(dark))
        .key("git-commit-message")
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
    let is_dark = dark();
    let t = tokens(is_dark);
    let border = t.metric("gitContext", "borderBottomWidth").px();
    let on_cancel = Rc::new(on_cancel);
    let cancel_press = on_cancel.clone();
    let esc_cancel = on_cancel.clone();
    let dismiss_cancel = on_cancel;
    let cancel_btn = crate::button::Button::secondary(cancel_label)
        .disabled(busy)
        .key(DISCARD_CANCEL)
        .autofocus(true)
        .on_press_tx(move |s, tx| cancel_press(s, tx))
        .build();
    let disable_confirm = busy || confirm_disabled;
    let confirm_btn = crate::button::Button::danger(confirm_label)
        .disabled(disable_confirm)
        .key(DISCARD_CONFIRM)
        .on_press_tx(on_confirm)
        .build();
    let font = t.text(TextRole::Small).mono();
    let paths = paths.to_vec();
    let rows = col()
        .full_width()
        .separate(Space::Xs)
        .growth(rune::GrowthSpec::default())
        .virtual_rows(
            paths.len(),
            font.line_px(),
            |_: &S, i| format!("discard-path-{i}").into(),
            move |_, i| {
                text(&paths[i])
                    .full_width()
                    .font(font)
                    .color(t.color("text-primary"))
                    .literal_direction()
                    .wrap_anywhere()
            },
        );
    let path_list = col()
        .key("git-discard-paths")
        .role("region")
        .label(scope)
        .focusable(true)
        .full_width()
        .shrink()
        .min_h(0.0)
        .max_h(9.0 * (font.line_px() + t.space(Space::Xs).px()) + 2.0 * t.space(Space::Sm).px())
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .pad(Space::Sm)
        .separate(Space::Xs)
        .fill(t.color("surface-inset"))
        .border(border, t.color("border-base"))
        .border_layout()
        .child(
            text(scope)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .wrap_anywhere()
                .content_direction(),
        )
        .child(rows);
    let path_list = crate::list_row::apply_focus_ring(
        path_list,
        is_dark,
        crate::list_row::RowFocusRing::Default,
    );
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
        .shrink()
        .min_h(0.0)
        .pad(Space::Md)
        .separate(Space::Md)
        .child(
            text(message)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap(),
        )
        .child(crate::layout::thin_scroll_bar(path_list))
        .child(crate::button::confirm_footer(cancel_btn, confirm_btn));
    let card = col()
        .key(DISCARD_DIALOG)
        .role("alertdialog")
        .label(title)
        .full_width()
        .max_w(420.0)
        .shrink()
        .min_h(0.0)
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
