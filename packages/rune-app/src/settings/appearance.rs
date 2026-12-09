use super::Preferences;
#[cfg(any(target_arch = "wasm32", mobile))]
use super::web;
#[cfg(target_arch = "wasm32")]
use super::web_contrast;
use crate::{State, strings};
use rune::{Cx, El};

pub(crate) fn render(s: &State, cx: &mut Cx<State>, view: impl FnOnce(&mut Cx<State>) -> El) -> El {
    #[cfg(any(target_arch = "wasm32", mobile))]
    s.settings.web.commit_palette(
        &s.settings.shared,
        cx.system_dark(),
        !web::pairing_required(s),
    );
    let prefs = s.settings.shared.borrow();
    if awaiting_appearance(s, &prefs) {
        return rune::el().key("preferences-bootstrap");
    }
    #[cfg(target_arch = "wasm32")]
    let more = s
        .settings
        .contrast
        .as_ref()
        .is_some_and(web_contrast::Watch::more);
    #[cfg(not(target_arch = "wasm32"))]
    let more = cx.system_increased_contrast();
    #[cfg(any(target_arch = "wasm32", mobile))]
    let include_preview = s.settings.web.shown() && !web::pairing_required(s);
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    let include_preview = false;
    render_with(cx, &prefs, more, include_preview, |cx| {
        let body = view(cx);
        #[cfg(target_arch = "wasm32")]
        {
            let editing = s.draft.focused
                || crate::agent::focused_field_key(s).is_some()
                || crate::platform::web_text_input_focused();
            let keyboard_inset = crate::platform::keyboard_inset(editing);
            // Opening or closing a modal or soft keyboard must keep the shell at the same Rune path.
            rune_theme_codenomad::layout::web_root(
                body,
                web::view(s, &prefs, more, cx),
                keyboard_inset,
            )
        }
        #[cfg(mobile)]
        {
            // Android draws the window under its system bars and keyboard: keep the shell, the
            // in-app Settings overlay, and native sign-in recovery above it clear of them while
            // keeping the shell at one Rune path.
            let root =
                rune_theme_codenomad::layout::web_root(body, web::view(s, &prefs, more, cx), 0.0);
            let auth = crate::chat::authentication::dialog(s).into_iter().collect();
            let mut menu = Vec::new();
            crate::shell::render::popup_fallback(s, cx, &mut menu);
            rune_theme_codenomad::layout::with_overlays(
                rune_theme_codenomad::layout::safe_area(
                    cx,
                    rune_theme_codenomad::layout::with_overlays(root, auth),
                ),
                menu,
            )
        }
        #[cfg(not(any(target_arch = "wasm32", mobile)))]
        body
    })
}

pub(super) fn awaiting_appearance(s: &State, prefs: &Preferences) -> bool {
    prefs.awaiting_appearance()
        || prefs.backend.is_none()
            && (s
                .screen
                .launcher()
                .is_some_and(|launcher| launcher.pending && !launcher.authentication_required)
                || s.screen.launcher().is_none()
                    && s.incoming.is_some()
                    && s.phase == crate::Phase::Loading)
}

pub(crate) fn render_with<S>(
    cx: &mut Cx<S>,
    prefs: &Preferences,
    system_more: bool,
    include_preview: bool,
    view: impl FnOnce(&mut Cx<S>) -> El,
) -> El {
    let system_dark = cx.system_dark();
    #[cfg(not(target_arch = "wasm32"))]
    prefs.note_system_dark(system_dark);
    let dark = prefs.dark(system_dark);
    let locale = prefs.locale().unwrap_or_else(strings::locale);
    use rune_theme_codenomad::layout::Layout;
    let more = effective_contrast(prefs.contrast(), system_more);
    let palette = prefs.resolved_palette(dark, more, include_preview);
    rune_theme_codenomad::settings::render(cx, dark, palette, |cx| {
        strings::with_locale(locale, || view(cx).locale_direction(locale))
    })
}

pub(super) fn effective_contrast(preference: &str, system: bool) -> bool {
    preference == "on" || preference == "auto" && system
}

pub(crate) fn app_locale(s: &State) -> &'static str {
    s.settings
        .shared
        .borrow()
        .locale()
        .unwrap_or_else(strings::locale)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn app_dark(s: &State) -> bool {
    s.settings.shared.borrow().resolved_dark()
}
