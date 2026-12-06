//! Shared dismissal geometry resolved from the actual Solid window primitive.
pub use crate::icons::X_MARK as CLOSE;
use crate::tokens;
use rune::{El, row};

pub fn close_button(dark: bool, hovered: bool) -> El {
    let t = tokens(dark);
    let (w, h) = if crate::layout::touch_controls() {
        let side = t.length(crate::Length::TouchTarget).px();
        (side, side)
    } else {
        (
            t.metric("windowIcon", "width").px(),
            t.metric("windowIcon", "height").px(),
        )
    };
    crate::icon_button::IconButton::<()>::action(&CLOSE, "")
        .no_help()
        .dimensions(w, h)
        .radius(t.metric("windowIcon", "borderRadius").px())
        .icon_size(t.metric("windowIconGlyph", "width").px())
        .force_hovered(hovered)
        .no_focus_ring()
        .activate_on_space(false)
        .build_for(dark)
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            t.metric("windowIconFocus", "outlineOffset").px(),
            t.color("focus-ring-color"),
        )
}

/// An exact component crop: its CSS control dimensions also define the scene.
pub fn gallery_surface(dark: bool, control: El) -> El {
    row()
        .w_full()
        .h_full()
        .fill(tokens(dark).color("surface-overlay"))
        .child(control)
}
