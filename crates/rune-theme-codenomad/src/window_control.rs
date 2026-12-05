//! Shared dismissal geometry resolved from the actual Solid window primitive.
pub use crate::icons::X_MARK as CLOSE;
use crate::tokens;
use rune::{El, icon, row};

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
    row()
        .w(w)
        .h(h)
        .radius(t.metric("windowIcon", "borderRadius").px())
        .center()
        .fill(if hovered {
            t.color("surface-interactive-hover")
        } else {
            rune::Color::TRANSPARENT
        })
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            t.metric("windowIconFocus", "outlineOffset").px(),
            t.color("focus-ring-color"),
        )
        .child(
            icon(&CLOSE, t.metric("windowIconGlyph", "width").px())
                .color(t.color(if hovered {
                    "text-primary"
                } else {
                    "text-muted"
                }))
                .a11y_hidden(),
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
