use crate::{
    Space, TextRole,
    button::{Button, confirm_footer},
    kit,
    layout::{self, Layout},
    tokens,
};
use rune::{El, KeyEvent, Tx, col, row, text};

pub const DIALOG: &str = "blank-cleanup-dialog";
pub const CANCEL: &str = "blank-cleanup-cancel";
pub const CONFIRM: &str = "blank-cleanup-confirm";

#[allow(clippy::too_many_arguments)]
pub fn dialog<S: 'static>(
    title: &str,
    message: &str,
    detail: &str,
    cancel_label: &str,
    confirm_label: &str,
    viewport: (f32, f32),
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let k = kit(layout::dark());
    let inset = t.space(Space::Md).px();
    let vw = if viewport.0 > 0.0 { viewport.0 } else { 1400.0 };
    let width = (vw - inset * 2.0).clamp(0.0, 440.0);
    let cancel_btn = Button::secondary(cancel_label)
        .key(CANCEL)
        .autofocus(true)
        .on_press_tx(on_cancel)
        .build();
    let confirm_btn = Button::danger(confirm_label)
        .key(CONFIRM)
        .on_press_tx(on_confirm)
        .build();
    let header = row()
        .full_width()
        .center_y()
        .justify_between()
        .pad(Space::Sm)
        .separate(Space::Sm)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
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
        .child(
            text(detail)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap(),
        )
        .child(confirm_footer(cancel_btn, confirm_btn));
    // Solid opens deepConfirm with dismissible: false, so outside clicks stay inert.
    let surface = col()
        .key(DIALOG)
        .role("alertdialog")
        .label(title)
        .w(width)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(header)
        .child(body);
    let card = k
        .elevate(surface, &k.elevation.overlay)
        .on_key(on_key)
        .modal_tx(true, |_: &mut S, _: &mut Tx| {});
    super::dialogs::centered_modal_backdrop(DIALOG, card)
}
