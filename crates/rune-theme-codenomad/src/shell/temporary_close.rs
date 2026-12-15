use crate::{
    Space, TextRole,
    button::{Button, modal_footer},
    layout::{self, Layout},
    tokens,
    window_frame::{
        HeaderSurface, UtilityHeader, WindowElevation, WindowFrame, clamped_modal_width,
    },
};
use rune::{El, KeyEvent, Tx, col, text};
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
    let dark = layout::dark();
    let t = tokens(dark);
    let width = clamped_modal_width(viewport.0, 440.0, 1400.0);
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
    let header = UtilityHeader::new(title)
        .surface(HeaderSurface::Chrome)
        .title_role(TextRole::Label)
        .pad_uniform(Space::Sm)
        .close_control(close_control)
        .build_for(dark);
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
    let card = WindowFrame::new(title)
        .alert()
        .key(DIALOG)
        .width_px(width)
        .header(header)
        .child(body)
        .elevation(WindowElevation::Overlay)
        .build_for(dark)
        .on_key(on_key);
    crate::window_frame::CenteredDialog::alert(DIALOG, card)
        .click_outside(true)
        .close_disabled(busy)
        .on_close_tx(move |s: &mut S, tx| dismiss_action(s, tx))
        .build_for(dark)
}
