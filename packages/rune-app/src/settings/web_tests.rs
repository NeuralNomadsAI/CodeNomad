use super::web::{entry, pairing_required, view};
use crate::State;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use rune_theme_codenomad::layout;

#[cfg(not(target_arch = "wasm32"))]
mod auth_recovery;
mod navigation_and_drafts;
#[cfg(not(target_arch = "wasm32"))]
mod persistence_and_drain;
#[cfg(not(target_arch = "wasm32"))]
mod remote_and_sidecars;
#[cfg(not(target_arch = "wasm32"))]
mod websearch_key;

pub(super) fn inline_runtime(size: (f32, f32)) -> Runtime<State> {
    let mut state = crate::init();
    state.window_size = [size.0, size.1];
    {
        let mut prefs = state.settings.shared.borrow_mut();
        prefs.fixture();
        prefs.fixture_locale("en");
    }
    let mut rt = Runtime::new(
        state,
        |s, cx| {
            s.settings.web.commit_palette(
                &s.settings.shared,
                cx.system_dark(),
                !pairing_required(s),
            );
            let prefs = s.settings.shared.borrow();
            let more = cx.system_increased_contrast();
            let include_preview = s.settings.web.shown() && !pairing_required(s);
            crate::settings::appearance::render_with(cx, &prefs, more, include_preview, |cx| {
                let body = layout::action_row().child(entry(s, cx.touch_controls(), false));
                #[cfg(not(target_arch = "wasm32"))]
                let mut overlays: Vec<_> =
                    crate::chat::authentication::dialog(s).into_iter().collect();
                #[cfg(target_arch = "wasm32")]
                let mut overlays = Vec::new();
                crate::shell::notifications::app_toast_layer(s, &mut overlays);
                layout::safe_area(
                    cx,
                    layout::with_overlays(
                        layout::web_root(body, view(s, &prefs, more, cx), 0.0),
                        overlays,
                    ),
                )
            })
        },
        size,
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.frame(0.02);
    rt
}

fn click_key(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("expected element key `{key}` to be mounted"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    rt.frame(0.02);
}

fn press_escape(rt: &mut Runtime<State>) {
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(0.02);
    rt.frame(0.02);
}
