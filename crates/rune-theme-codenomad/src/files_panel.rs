//! Shared Files right-panel viewport primitives used by Workspace and Git modes.
use crate::{
    Space,
    layout::{Layout, dark},
    list_row::{DESKTOP_ROW_MIN_HEIGHT, TOUCH_ROW_MIN_HEIGHT},
    primitives::ScrollBookmark,
    search_field::FieldSize,
    tokens,
};
use rune::{El, ScrollSpec, Tx, col};

pub const PANEL_KEY: &str = "git-panel";
const BODY_KEY: &str = "git-panel-body";

fn body_min_height() -> f32 {
    let dark = dark();
    let touch = crate::layout::touch_controls();
    let t = tokens(dark);
    let control = FieldSize::Compact.height(dark, touch);
    let search_bar = control + t.space(Space::Sm).px() * 2.0;
    let status_bar = control + t.space(Space::Xs).px() * 2.0;
    let row = if touch {
        TOUCH_ROW_MIN_HEIGHT
    } else {
        DESKTOP_ROW_MIN_HEIGHT
    };
    search_bar + status_bar + row * 2.0
}

pub fn panel() -> El {
    col()
        .full_width()
        .full_height()
        .min_h(0.0)
        .fill(tokens(dark()).color("surface-secondary"))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
}

pub fn with_overlays(panel: El, overlays: Vec<El>) -> El {
    rune_kit::root(panel.hover_scrollbar(), overlays)
}

pub fn reveal_viewport(tx: &mut Tx, viewport_key: &str) {
    tx.scroll_into_view_in(PANEL_KEY, viewport_key);
}

fn reveal_on_focus(el: El, target: &'static str) -> El {
    el.on_focus_within_change_any(move |within, tx| {
        tx.live_only();
        if within && tx.focus_visible() {
            reveal_viewport(tx, target);
            if let Some(path) = tx.focused_path() {
                tx.scroll_into_view(path.to_owned());
            }
        }
    })
}

pub fn body(content: El) -> El {
    reveal_on_focus(
        col()
            .key(BODY_KEY)
            .full_width()
            .remaining()
            .min_h(body_min_height())
            .child(content),
        BODY_KEY,
    )
}

pub fn saved_scroll<S: 'static>(key: &'static str, bookmark: &ScrollBookmark) -> El {
    reveal_on_focus(crate::primitives::saved_scroll::<S>(key, bookmark), key)
}
