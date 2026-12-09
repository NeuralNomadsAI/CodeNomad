use crate::{
    Space, TextRole,
    button::{Button, modal_footer},
    kit,
    layout::{self, Layout},
    tokens,
};
use rune::{El, KeyEvent, Tx, col, row, text};
use std::rc::Rc;

pub const DIALOG: &str = "temporary-close-dialog";
pub const CLOSE: &str = "temporary-close-dismiss";
pub const CANCEL: &str = "temporary-close-cancel";
pub const KEEP: &str = "temporary-close-keep";
pub const DISCARD: &str = "temporary-close-discard";

#[allow(clippy::too_many_arguments)]
pub fn dialog<S: 'static>(
    title: &str,
    message: &str,
    close_control: El,
    cancel_label: &str,
    keep_label: &str,
    discard_label: &str,
    busy: bool,
    viewport: (f32, f32),
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_keep: impl Fn(&mut S, &mut Tx) + 'static,
    on_discard: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let k = kit(layout::dark());
    let inset = t.space(Space::Md).px();
    let vw = if viewport.0 > 0.0 { viewport.0 } else { 1400.0 };
    let width = (vw - inset * 2.0).clamp(0.0, 440.0);
    let on_cancel = Rc::new(on_cancel);
    let cancel_press = on_cancel.clone();
    let dismiss_action = on_cancel;
    let keep_btn = Button::primary(keep_label)
        .disabled(busy)
        .key(KEEP)
        .on_press_tx(on_keep)
        .build();
    let cancel_btn = Button::secondary(cancel_label)
        .disabled(busy)
        .key(CANCEL)
        .autofocus(true)
        .on_press_tx(move |s, tx| cancel_press(s, tx))
        .build();
    let discard_btn = Button::danger(discard_label)
        .disabled(busy)
        .key(DISCARD)
        .on_press_tx(on_discard)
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
        )
        .child(close_control);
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
        .child(modal_footer([cancel_btn, discard_btn, keep_btn]));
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
        .modal_tx(true, move |s, tx| dismiss_action(s, tx));
    super::dialogs::centered_modal_backdrop(DIALOG, card)
}
