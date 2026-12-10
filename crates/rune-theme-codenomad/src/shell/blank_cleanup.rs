use crate::{
    Space, TextRole,
    button::{Button, confirm_footer},
    layout::{self, Layout},
    tokens,
    window_frame::{
        HeaderSurface, UtilityHeader, WindowElevation, WindowFrame, clamped_modal_width,
    },
};
use rune::{El, KeyEvent, Tx, col, text};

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
    let dark = layout::dark();
    let t = tokens(dark);
    let width = clamped_modal_width(viewport.0, 440.0, 1400.0);
    let cancel_btn = Button::secondary(cancel_label)
        .key(CANCEL)
        .autofocus(true)
        .on_press_tx(on_cancel)
        .build();
    let confirm_btn = Button::danger(confirm_label)
        .key(CONFIRM)
        .on_press_tx(on_confirm)
        .build();
    let header = UtilityHeader::new(title)
        .surface(HeaderSurface::Chrome)
        .title_role(TextRole::Label)
        .pad_uniform(Space::Sm)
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
        .child(
            text(detail)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap(),
        )
        .child(confirm_footer(cancel_btn, confirm_btn));
    // Solid opens deepConfirm with dismissible: false, so outside clicks stay inert.
    let card = WindowFrame::new(title)
        .alert()
        .key(DIALOG)
        .width_px(width)
        .header(header)
        .child(body)
        .elevation(WindowElevation::Overlay)
        .build_for(dark)
        .on_key(on_key)
        .modal_tx(true, |_: &mut S, _: &mut Tx| {});
    super::dialogs::centered_modal_backdrop(DIALOG, card)
}
