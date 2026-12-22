//! Native desktop OS window host for the Direct channel ("Fil direct").
use crate::State;
use rune::Tx;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use {
    crate::strings::t,
    rune::{Cx, El, WindowHandle},
    rune_theme_codenomad::{
        layout::Layout,
        shell::{CloseResponse, direct as theme},
    },
};

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) struct NativeWindow {
    pub(super) handle: Option<WindowHandle>,
    pub(super) shown: bool,
    pub(super) visible: bool,
    pub(super) width: f32,
    pub(super) title_locale: Option<&'static str>,
    pub(super) mount: u64,
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
impl Default for NativeWindow {
    fn default() -> Self {
        Self {
            handle: None,
            shown: false,
            visible: false,
            width: theme::NATIVE_DEFAULT_SIZE.0,
            title_locale: None,
            mount: 0,
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
#[derive(Default)]
pub(super) struct NativeWindow;

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn available(s: &State) -> bool {
    s.preview.window.is_some()
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub(super) fn available(_s: &State) -> bool {
    false
}

pub(super) fn is_hosting(s: &State) -> bool {
    s.shell.direct.opened && available(s)
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn is_split(s: &State) -> bool {
    theme::is_split_width(s.shell.direct.native.width)
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub(super) fn is_split(_s: &State) -> bool {
    false
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn open_or_focus(s: &mut State, tx: &mut Tx) {
    if !available(s) {
        return;
    }
    let existing = s
        .shell
        .direct
        .native
        .handle
        .as_ref()
        .filter(|w| !w.is_closed() && w.failure().is_none())
        .cloned();
    if let Some(window) = existing {
        s.shell.direct.native.shown = true;
        s.shell.direct.native.visible = true;
        window.show();
        window.open();
        window.focus();
        return;
    }
    let locale = crate::settings::app_locale(s);
    let title = crate::strings::with_locale(locale, || t("direct.title").to_owned());
    let wake = s.wake.clone();
    let spec = theme::native_window_spec(
        title,
        content,
        move |_| wake(),
        visibility,
        close_request,
        closed,
    );
    let native = &mut s.shell.direct.native;
    native.title_locale = Some(locale);
    native.mount = native.mount.wrapping_add(1);
    native.shown = true;
    native.visible = true;
    native.handle = Some(tx.open_shared_window(spec));
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub(super) fn open_or_focus(_s: &mut State, _tx: &mut Tx) {}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn hide(s: &mut State) {
    s.shell.direct.native.shown = false;
    s.shell.direct.native.visible = false;
    if let Some(window) = s
        .shell
        .direct
        .native
        .handle
        .as_ref()
        .filter(|w| !w.is_closed())
    {
        window.hide();
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub(super) fn hide(_s: &mut State) {}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn visibility(s: &mut State, visible: bool, _tx: &mut Tx) {
    s.shell.direct.native.visible = visible;
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn close_request(s: &mut State, tx: &mut Tx) -> CloseResponse {
    s.shell.direct.native.shown = false;
    s.shell.direct.native.visible = false;
    super::view::close_from_native(s, tx);
    CloseResponse::Close
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn closed(s: &mut State, tx: &mut Tx) {
    s.shell.direct.native.shown = false;
    s.shell.direct.native.visible = false;
    s.shell.direct.native.handle = None;
    if s.shell.direct.opened {
        super::view::close_from_native(s, tx);
    }
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn sync(s: &mut State, tx: &mut Tx) -> bool {
    let Some(window) = s.shell.direct.native.handle.clone() else {
        return false;
    };
    if window.is_closed() || window.failure().is_some() {
        let was_open = s.shell.direct.opened || s.shell.direct.native.shown;
        s.shell.direct.native.handle = None;
        s.shell.direct.native.shown = false;
        s.shell.direct.native.visible = false;
        if s.shell.direct.opened {
            super::view::close_from_native(s, tx);
        }
        return was_open;
    }
    false
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub(super) fn sync(_s: &mut State, _tx: &mut Tx) -> bool {
    false
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) fn shutdown(s: &mut State) {
    s.shell.direct.native.shown = false;
    s.shell.direct.native.visible = false;
    if let Some(window) = s.shell.direct.native.handle.take() {
        window.hide();
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub(crate) fn shutdown(_s: &mut State) {}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn measure_width(s: &mut State, bounds: [f32; 4], tx: &mut Tx) {
    if bounds[2] > 0.0 && (s.shell.direct.native.width - bounds[2]).abs() >= 0.5 {
        s.shell.direct.native.width = bounds[2];
        tx.instant();
    }
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn content(s: &State, cx: &mut Cx<State>) -> El {
    if !s.shell.direct.opened {
        return rune::el();
    }
    let locale = crate::settings::app_locale(s);
    let mount = s.shell.direct.native.mount;
    rune_theme_codenomad::shell::apply_zoom(cx, s.ui_zoom);
    crate::settings::render(s, cx, |_| {
        let mut root = rune::col()
            .key(format!("direct-window-mount-{mount}"))
            .full_width()
            .full_height()
            .child(super::view::render_native_window(s));
        if s.shell.direct.native.title_locale != Some(locale) {
            root = root.child(
                rune::el()
                    .key(format!("direct-window-title-{locale}"))
                    .on_layout_tx(move |s: &mut State, _, tx| {
                        s.shell.direct.native.title_locale = Some(locale);
                        tx.set_title(crate::strings::with_locale(locale, || t("direct.title")));
                    }),
            );
        }
        root
    })
}
