use super::dark;
use crate::Space;
use rune::El;

pub fn dialog<S: 'static>(
    key: &str,
    title: &str,
    close_label: &str,
    on_close: impl Fn(&mut S) + Clone + 'static,
) -> rune_kit::Dialog {
    use crate::window_control::CloseKind;
    let press = on_close.clone();
    rune_kit::Dialog::new(key, title)
        .header(false)
        .close_button(false)
        .on_close(on_close)
        .child(
            crate::window_frame::UtilityHeader::new(title)
                .key("header")
                .surface(crate::window_frame::HeaderSurface::Plain)
                .pad_uniform(Space::Md)
                .close_button(
                    CloseKind::Window,
                    close_label,
                    Some("close"),
                    move |s, _| press(s),
                )
                .build(),
        )
}

pub fn waiting_dialog(key: &str, title: &str) -> rune_kit::Dialog {
    rune_kit::Dialog::new(key, title)
        .header(false)
        .close_button(false)
        .click_outside(false)
        .close_disabled(true)
        .child(
            crate::window_frame::UtilityHeader::new(title)
                .key("header")
                .surface(crate::window_frame::HeaderSurface::Plain)
                .pad_uniform(Space::Md)
                .build(),
        )
}

/// Mounts a content-height [`rune_kit::Dialog`] with the active theme.
pub fn mount_dialog(dialog: rune_kit::Dialog, layers: &mut Vec<El>) {
    dialog.fit().build(&crate::kit(dark()), layers);
}

/// Centered confirmation modal resolved against the active appearance.
pub fn confirmation<S: 'static>(
    message: &str,
    cancel: &str,
    confirm: &str,
    decide: impl Fn(&mut S, bool, &mut rune::Tx) + 'static,
) -> El {
    crate::document_reader::editor::confirmation(dark(), message, cancel, confirm, decide)
}

/// Destructive centered confirmation modal resolved against the active appearance.
pub fn confirmation_danger<S: 'static>(
    message: &str,
    cancel: &str,
    confirm: &str,
    decide: impl Fn(&mut S, bool, &mut rune::Tx) + 'static,
) -> El {
    crate::document_reader::editor::confirmation_danger(dark(), message, cancel, confirm, decide)
}

/// Destructive centered confirmation modal with extra rows resolved against the active appearance.
pub fn confirmation_with_danger<S: 'static>(
    message: &str,
    extra: Vec<El>,
    cancel: &str,
    confirm: &str,
    decide: impl Fn(&mut S, bool, &mut rune::Tx) + 'static,
) -> El {
    crate::document_reader::editor::confirmation_with_danger(
        dark(),
        message,
        extra,
        cancel,
        confirm,
        decide,
    )
}

pub fn combobox<S: 'static>(
    key: &str,
    label: &str,
    search_label: &str,
    state: &rune_kit::ComboboxState,
    options: &[rune_kit::ComboboxOption],
    access: impl for<'a> Fn(&'a mut S) -> &'a mut rune_kit::ComboboxState + 'static,
) -> crate::select::Combobox<S> {
    crate::select::combobox(key, label, search_label, state, options, access)
}
