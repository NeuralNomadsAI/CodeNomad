use super::Preferences;
#[cfg(any(target_arch = "wasm32", mobile))]
use super::web;
#[cfg(target_arch = "wasm32")]
use super::web_contrast;
use crate::{State, strings};
use rune::{Cx, El};

pub(crate) fn render(s: &State, cx: &mut Cx<State>, view: impl FnOnce(&mut Cx<State>) -> El) -> El {
    render_with_toasts(s, cx, view, |_, _| {})
}

pub(crate) fn render_with_toasts(
    s: &State,
    cx: &mut Cx<State>,
    view: impl FnOnce(&mut Cx<State>) -> El,
    toasts: impl FnOnce(&State, &mut Vec<El>),
) -> El {
    #[cfg(any(target_arch = "wasm32", mobile))]
    s.settings.web.commit_palette(
        &s.settings.shared,
        cx.system_dark(),
        !web::pairing_required(s),
    );
    let prefs = s.settings.shared.borrow();
    prefs.note_system_dark(cx.system_dark());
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
            let mut top = Vec::new();
            if !web::pairing_required(s) {
                toasts(s, &mut top);
            }
            // Opening or closing a modal or soft keyboard must keep the shell at the same Rune path.
            rune_theme_codenomad::layout::with_overlays(
                rune_theme_codenomad::layout::web_root(
                    body,
                    web::view(s, &prefs, more, cx),
                    cx.keyboard_inset(),
                ),
                top,
            )
        }
        #[cfg(mobile)]
        {
            // Android draws the window under its system bars and keyboard: keep the shell, the
            // in-app Settings overlay, native sign-in recovery, and toasts above it clear of them
            // while keeping the shell at one Rune path.
            let root =
                rune_theme_codenomad::layout::web_root(body, web::view(s, &prefs, more, cx), 0.0);
            let mut overlays: Vec<_> = s.direct_authentication.dialog(s).into_iter().collect();
            toasts(s, &mut overlays);
            let mut menu = Vec::new();
            s.shell.popup_fallback(s, cx, &mut menu);
            rune_theme_codenomad::layout::with_overlays(
                rune_theme_codenomad::layout::safe_area(
                    cx,
                    rune_theme_codenomad::layout::with_overlays(root, overlays),
                ),
                menu,
            )
        }
        #[cfg(not(any(target_arch = "wasm32", mobile)))]
        {
            let _ = toasts;
            body
        }
    })
}

pub(super) fn awaiting_appearance(s: &State, prefs: &Preferences) -> bool {
    !(matches!(s.settings.blank, Blank::Over) && own_server(s))
        && (prefs.awaiting_appearance()
            || prefs.backend.is_none()
                && (s
                    .screen
                    .launcher()
                    .is_some_and(|launcher| launcher.pending && !launcher.authentication_required)
                    || s.screen.launcher().is_none()
                        && s.incoming.is_some()
                        && s.phase == crate::Phase::Loading))
}

/// The blank first frame avoids showing the home in the wrong theme. A desktop whose own server is
/// slow must not leave its window blank: past this second it is drawn, and stays drawn until the
/// appearance arrives. Web, Android and other servers stay blank: a second is ordinary there.
const BLANK_SECONDS: f64 = 1.0;

#[derive(Clone, Copy, Default)]
pub(super) enum Blank {
    #[default]
    Unlimited,
    Until(f64),
    Over,
    /// The appearance arrived: later waits are not limited.
    Ended,
}

const BLANK_WAKE: rune::WakeKey = rune::WakeKey::new(u64::from_be_bytes(*b"cn_blank"));

fn own_server(s: &State) -> bool {
    s.screen
        .launcher()
        .is_some_and(|launcher| launcher.booting() || launcher.has_local_host())
}

pub(crate) fn limit_blank(s: &mut State, now: f64, tx: &mut rune::Tx) -> bool {
    let own = own_server(s);
    let mut prefs = s.settings.shared.borrow_mut();
    let waiting = awaiting_appearance(s, &prefs);
    let before = s.settings.blank;
    s.settings.blank = match before {
        _ if prefs.appearance_arrived() => Blank::Ended,
        Blank::Ended => Blank::Ended,
        _ if !own => Blank::Unlimited,
        Blank::Over => Blank::Over,
        // A read that failed before the limit leaves nothing to time.
        _ if !waiting => Blank::Unlimited,
        Blank::Until(deadline) if now >= deadline => Blank::Over,
        until @ Blank::Until(_) => until,
        Blank::Unlimited => Blank::Until(now + BLANK_SECONDS),
    };
    match s.settings.blank {
        Blank::Until(deadline) => tx.wake_at_key(BLANK_WAKE, deadline),
        _ if matches!(before, Blank::Until(_)) => tx.cancel_wake(BLANK_WAKE),
        _ => {}
    }
    let over = matches!(s.settings.blank, Blank::Over);
    if prefs.blank_over == over {
        return false;
    }
    prefs.blank_over = over;
    // The Preferences window draws from these preferences.
    if let Some(wake) = &prefs.window_wake {
        wake();
    }
    true
}

pub(crate) fn render_with<S>(
    cx: &mut Cx<S>,
    prefs: &Preferences,
    system_more: bool,
    include_preview: bool,
    view: impl FnOnce(&mut Cx<S>) -> El,
) -> El {
    let system_dark = cx.system_dark();
    prefs.note_system_dark(system_dark);
    let dark = prefs.dark(system_dark);
    let locale = prefs.locale().unwrap_or_else(strings::locale);
    use rune_theme_codenomad::layout::Layout;
    let more = effective_contrast(prefs.contrast(), system_more);
    let palette = prefs.resolved_palette(dark, more, include_preview);
    rune_theme_codenomad::settings::render(cx, dark, palette, |cx| {
        strings::with_locales(locale, prefs.format_locale_override(), || {
            view(cx).locale_direction(locale)
        })
    })
}

pub(super) fn effective_contrast(preference: &str, system: bool) -> bool {
    preference == "on" || preference == "auto" && system
}

impl super::Host {
    pub(crate) fn app_locale(&self) -> &'static str {
        self.shared
            .borrow()
            .locale()
            .unwrap_or_else(strings::locale)
    }

    pub(crate) fn format_locale_override(&self) -> Option<&'static str> {
        self.shared.borrow().format_locale_override()
    }
}

pub(crate) fn app_locale(s: &State) -> &'static str {
    s.settings.app_locale()
}

/// Locale passed to system TTS and system dictation (`None` follows the OS or browser).
pub(crate) fn speech_locale(s: &State) -> Option<&'static str> {
    s.settings.shared.borrow().speech_locale()
}

pub(crate) fn app_dark(s: &State) -> bool {
    s.settings.shared.borrow().resolved_dark()
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub(super) fn sync_non_desktop_locale(s: &State, locale: &'static str) {
    if s.settings
        .last_display
        .as_ref()
        .is_none_or(|(last, ..)| last[0] != locale)
    {
        rune_theme_codenomad::shell::native_locale(locale);
        #[cfg(target_arch = "wasm32")]
        if let Some(root) = web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| document.document_element())
        {
            let _ = root.set_attribute("lang", locale);
            let _ = root.set_attribute("dir", rune_theme_codenomad::catalogue::direction(locale));
        }
    }
}
