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
use std::rc::Rc;

pub const TRIGGER: &str = "rename-project-tab";
pub const DIALOG: &str = "tab-rename-dialog";

pub fn trigger<S: 'static>(
    label: &'static str,
    help: String,
    open: bool,
    touch: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    crate::icon_button::IconButton::disclosure(&super::icons::PENCIL, label, open)
        .help(help)
        .control_size(if touch {
            rune_kit::ControlSize::Large
        } else {
            rune_kit::ControlSize::Regular
        })
        .key(TRIGGER)
        .activate_on_space(false)
        .on_press_tx(invoke)
        .build()
}

#[allow(clippy::too_many_arguments)]
pub fn dialog<S: 'static>(
    title: &str,
    field_label: &str,
    input: El,
    close_control: El,
    cancel_label: &str,
    confirm_label: &str,
    viewport: (f32, f32),
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let width = clamped_modal_width(viewport.0, 420.0, 1400.0);
    let on_cancel = Rc::new(on_cancel);
    let cancel_btn_action = on_cancel.clone();
    let dismiss_action = on_cancel;
    let header = UtilityHeader::new(title)
        .surface(HeaderSurface::Chrome)
        .title_role(TextRole::Label)
        .pad_uniform(Space::Sm)
        .close_control(close_control)
        .build_for(dark);
    let confirm_btn = Button::primary(confirm_label)
        .key("tab-rename-confirm")
        .on_press_tx(on_confirm)
        .build();
    let cancel_btn = Button::secondary(cancel_label)
        .key("tab-rename-cancel")
        .on_press_tx(move |s, tx| cancel_btn_action(s, tx))
        .build();
    let body = col()
        .full_width()
        .pad(Space::Md)
        .separate(Space::Sm)
        .child(
            text(field_label)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary")),
        )
        .child(input)
        .child(confirm_footer(cancel_btn, confirm_btn));
    let card = WindowFrame::new(title)
        .key(DIALOG)
        .width_px(width)
        .header(header)
        .child(body)
        .elevation(WindowElevation::Overlay)
        .build_for(dark)
        .on_key(on_key)
        .modal_tx(true, move |s, tx| dismiss_action(s, tx));
    super::dialogs::centered_modal_backdrop(DIALOG, card)
}
