use super::{Layout, dark};
use crate::{Space, tokens};
use rune::El;

pub fn caret_rect<S>(cx: &rune::Cx<S>, key: &str) -> Option<[f32; 4]> {
    cx.caret(key)
}

pub fn layout_rect<S>(cx: &rune::Cx<S>, key: &str) -> Option<[f32; 4]> {
    cx.layout(key)
}

pub fn window_layout<S>(cx: &rune::Cx<S>, key: &str) -> Option<[f32; 4]> {
    cx.window_layout(key)
}

pub fn layout_probe(key: impl Into<String>) -> El {
    rune::el().key(key.into()).absolute(0.0, 0.0).w(0.0).h(0.0)
}

pub fn announce_polite(tx: &mut rune::Tx, text: impl Into<String>) {
    tx.announce(text, rune::LiveRegion::Polite);
}

pub fn announce_alert(tx: &mut rune::Tx, message: &str) {
    tx.announce(message, rune::LiveRegion::Assertive);
}

pub fn with_overlays(base: El, layers: Vec<El>) -> El {
    rune_kit::root(base, layers)
}

/// Stable web root keeping the shell and its embedded modal at one Rune path while clearing an
/// overlaying soft keyboard reported via `Cx::keyboard_inset`.
pub fn web_root(body: El, modal: Option<El>, keyboard_inset: f32) -> El {
    let bottom = if keyboard_inset.is_finite() && keyboard_inset > 0.0 {
        keyboard_inset
    } else {
        0.0
    };
    rune::col()
        .key("web-root")
        .w_full()
        .h_full()
        .pb(bottom)
        .child(
            rune::el()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(body)
                .children(modal),
        )
}

/// Keeps `body` clear of a phone's status bar, cutout, navigation bar and keyboard, over a
/// surface that still reaches the screen's edges. A desktop window has no insets.
pub fn safe_area<S>(cx: &rune::Cx<S>, body: El) -> El {
    let [top, right, bottom, left] = cx.safe_area();
    let bottom = bottom.max(cx.keyboard_inset());
    rune::col()
        .key("safe-area")
        .w_full()
        .h_full()
        .pt(top)
        .pr(right)
        .pb(bottom)
        .pl(left)
        .secondary_surface()
        .child(
            rune::col()
                .key(SAFE_AREA_CONTENT)
                .w_full()
                .h_full()
                .child(body),
        )
}

/// The part of a phone screen [`safe_area`] leaves free of system bars and the keyboard.
pub const SAFE_AREA_CONTENT: &str = "safe-area-content";

/// Shared wrapping action groups follow the available native/browser width.
pub fn action_row() -> El {
    rune::row()
        .w_full()
        .flex_wrap()
        .items_center()
        .separate(Space::Sm)
}

pub fn font_families() -> (&'static str, &'static str) {
    let t = tokens(dark());
    (t.string("font-family-sans"), t.string("font-family-mono"))
}

pub fn initial_window() -> (f32, f32) {
    // The native host's local project window: src-tauri/src/local_windows.rs.
    (1400.0, 900.0)
}

pub fn app_spec<S: 'static>(
    title: &'static str,
    init: fn() -> S,
    view: fn(&S, &mut rune::Cx<S>) -> El,
) -> rune::AppSpec<S> {
    rune::AppSpec {
        families: font_families(),
        ..rune::AppSpec::new(title, initial_window(), init, view)
    }
}

pub fn run<S: 'static>(spec: rune::AppSpec<S>, closing: fn(&mut S, &mut rune::Tx)) {
    rune::App::new(spec)
        .on_close(closing)
        .on_quit(closing)
        .run();
}

#[cfg(not(target_arch = "wasm32"))]
pub fn headless_popup_runtime<S: 'static>(
    spec: rune::AppSpec<S>,
    on_popup_menu: fn(&mut S, rune::PopupMenuRequest, &mut rune::Tx),
    size: (f32, f32),
    env: rune::Env,
) -> rune::Runtime<S> {
    rune::App::new(spec)
        .on_popup_menu(on_popup_menu)
        .in_window_popup_menus(true)
        .headless_runtime(size, env)
}
