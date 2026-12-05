//! Menus the platform has no native pop-up for (Linux, phones), text fields' included, drawn in
//! the window above everything else.
pub use rune::PopupMenuRequest;
use rune::{El, Tx};

/// Adds `request` to `layer` with the app's kit, above raised surfaces, while Rune still waits for
/// its answer (`open`, from `Cx::popup_menu_fallback_open`), kept inside the part of a phone screen
/// the system bars and keyboard leave free. A pick or dismissal runs `close`, then answers the
/// runtime with the picked id or `None`.
pub fn popup_fallback<S: 'static>(
    open: bool,
    request: Option<&PopupMenuRequest>,
    close: fn(&mut S),
    layer: &mut Vec<El>,
) {
    let Some(request) = request.filter(|_| open) else {
        return;
    };
    let mut menu = Vec::new();
    let _ = rune_kit::Menu::from_popup_menu(
        "popup-fallback",
        request,
        move |s: &mut S, picked, tx: &mut Tx| {
            close(s);
            tx.resolve_popup_menu(picked);
        },
    )
    .boundary(crate::layout::SAFE_AREA_CONTENT)
    .build(&crate::kit(crate::layout::dark()), &mut menu);
    layer.extend(menu.into_iter().map(El::raise));
}
