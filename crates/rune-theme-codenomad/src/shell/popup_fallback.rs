//! Menus the platform has no native pop-up for (Linux, phones), text fields' included, drawn in
//! the window above everything else.
pub use rune::PopupMenuRequest;
use rune::{El, Tx};

/// Draws `request` over `base` with the app's kit. A pick or dismissal runs `close`, then answers
/// the runtime with the picked id or `None`.
pub fn popup_fallback<S: 'static>(
    base: El,
    request: Option<&PopupMenuRequest>,
    close: fn(&mut S),
) -> El {
    let Some(request) = request else {
        return base;
    };
    let mut layer = Vec::new();
    let _ = rune_kit::Menu::from_popup_menu(
        "popup-fallback",
        request,
        move |s: &mut S, picked, tx: &mut Tx| {
            close(s);
            tx.resolve_popup_menu(picked);
        },
    )
    .build(&crate::kit(crate::layout::dark()), &mut layer);
    crate::layout::with_overlays(base, layer)
}
