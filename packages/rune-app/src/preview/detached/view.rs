//! Floating preview toolbar navigation actions, layout measurement, and Rune view rendering.
use super::super::{PreviewHost, start_proxy_preview_on};
use crate::{State, backend::Backend, strings::t};
use codenomad_client::previews;
use rune::{Cx, El, Tx};
use rune_theme_codenomad::{layout, web_preview as theme};

fn connection(s: &State) -> Option<Backend> {
    s.preview.detached.as_ref()?.connection.clone()
}

/// Navigates the floating view, as `open_session_preview` does for the main window.
pub(in crate::preview) fn navigate(s: &mut State, url: &str, tx: &mut Tx) {
    let Some(session_id) = s.preview.detached.as_ref().map(|d| d.session_id.clone()) else {
        return;
    };
    super::super::navigate_session(s, &session_id, Some(url), connection(s));
    if let Some(detached) = &mut s.preview.detached {
        detached.viewport_picker_open = false;
    }
    super::super::sync(s);
    tx.instant();
}

fn submit_address(s: &mut State, tx: &mut Tx) {
    let Some(session_id) = s.preview.detached.as_ref().map(|d| d.session_id.clone()) else {
        return;
    };
    let raw = s
        .preview
        .sessions
        .get(&session_id)
        .map(|p| p.address.text.clone())
        .unwrap_or_default();
    match previews::normalize_url(&raw) {
        Ok(url) => navigate(s, &url, tx),
        Err(key) => {
            let message =
                crate::strings::with_locale(crate::settings::app_locale(s), || t(key).to_owned());
            if let Some(entry) = s.preview.sessions.get_mut(&session_id) {
                entry.error = Some(message);
            }
            tx.instant();
        }
    }
}

fn step(s: &mut State, forward: bool, tx: &mut Tx) {
    let Some(detached) = &mut s.preview.detached else {
        return;
    };
    let native = detached.platform.is_native_active();
    let session_id = detached.session_id.clone();
    let Some(entry) = s.preview.sessions.get_mut(&session_id) else {
        return;
    };
    let url = if native && entry.native_history_known {
        let native_step = if forward {
            entry.native_can_forward
        } else {
            entry.native_can_back
        };
        if native_step {
            entry.error = None;
            detached.viewport_picker_open = false;
            let moved = if forward {
                detached.platform.go_forward();
                entry.history.forward().is_some()
            } else {
                detached.platform.go_back();
                entry.history.back().is_some()
            };
            if moved {
                s.preview.note_history_changed(&session_id);
            }
            super::super::sync(s);
            tx.instant();
            return;
        }
        // The engine lost that entry: recreate the view at the logical step, as the main
        // window does.
        let Some(url) = entry.restore_native_step(forward) else {
            return;
        };
        detached.platform.close();
        url
    } else {
        let step = if forward {
            entry.history.forward()
        } else {
            entry.history.back()
        };
        let Some(url) = step.map(str::to_owned) else {
            return;
        };
        url
    };
    navigate(s, &url, tx);
}

fn reload(s: &mut State, tx: &mut Tx) {
    let Some(session_id) = s.preview.detached.as_ref().map(|d| d.session_id.clone()) else {
        return;
    };
    let Some(entry) = s.preview.sessions.get_mut(&session_id) else {
        return;
    };
    if entry.loading {
        return;
    }
    entry.error = None;
    if let Some(detached) = &mut s.preview.detached {
        detached.viewport_picker_open = false;
    }
    if entry.restricted && !entry.can_navigate_resolved() {
        let target = entry.target_url.clone();
        start_proxy_preview_on(s, &session_id, &target, connection(s));
    } else if let Some(detached) = &mut s.preview.detached {
        detached.platform.reload();
    }
    super::super::sync(s);
    tx.instant();
}

fn measure(s: &mut State, rect: [f32; 4], tx: &mut Tx) {
    let locale = crate::settings::app_locale(s);
    let Some(detached) = &mut s.preview.detached else {
        return tx.live_only();
    };
    let title_changed = detached.title_locale != Some(locale);
    if title_changed {
        detached.title_locale = Some(locale);
        tx.set_title(crate::strings::with_locale(locale, || {
            t("sessionPreview.title")
        }));
    }
    if s.preview.detached_bounds == Some(rect) {
        if !title_changed {
            tx.live_only();
        }
        return;
    }
    s.preview.detached_bounds = Some(rect);
    super::super::sync(s);
}

pub(in crate::preview) fn view(s: &State, cx: &mut Cx<State>) -> El {
    rune_theme_codenomad::shell::apply_zoom(cx, s.ui_zoom);
    // The app's selected appearance and palette, as the main window renders them.
    crate::settings::render(s, cx, |_| body(s))
}

fn open_external(s: &mut State, tx: &mut Tx) {
    let Some(session_id) = s.preview.detached.as_ref().map(|d| d.session_id.clone()) else {
        return;
    };
    if let Some(entry) = s.preview.sessions.get(&session_id)
        && !entry.restricted
        && previews::is_allowed_url(&entry.target_url)
    {
        let _ = tx.open_url(&entry.target_url);
    }
}

fn body(s: &State) -> El {
    let Some(detached) = &s.preview.detached else {
        return rune::el();
    };
    let Some(entry) = s.preview.sessions.get(&detached.session_id) else {
        return rune::el();
    };
    let native = detached.platform.is_native_active();
    let compact = s
        .preview
        .detached_bounds
        .is_some_and(|[_, _, width, _]| theme::compact_toolbar(width));
    let picker =
        super::super::viewport_picker::trigger_detached(entry, detached.viewport_picker_open);
    let strip = super::super::viewport_picker::strip_detached(entry, detached.viewport_picker_open);
    let controls = [
        picker,
        Some(theme::detach_button(
            t("sessionPreview.redock"),
            true,
            super::redock,
        )),
    ]
    .into_iter()
    .flatten();
    use rune_theme_codenomad::window_control::{CloseKind, close_button};
    let close = close_button(CloseKind::Window, t("sessionPreview.close"), super::closed)
        .key("web-preview-close");
    let session_id = detached.session_id.clone();
    let toolbar = theme::toolbar(
        t("sessionPreview.title"),
        compact,
        true,
        None,
        &entry.address,
        t("sessionPreview.open.label"),
        t("sessionPreview.open.placeholder"),
        entry.can_back(native),
        entry.can_forward(native),
        entry.loading,
        t("sidecars.back"),
        t("sessionPreview.forward"),
        t("sidecars.refresh"),
        t("sidecars.go"),
        t("sessionList.status.clear"),
        |s: &mut State, tx: &mut Tx| step(s, false, tx),
        |s: &mut State, tx: &mut Tx| step(s, true, tx),
        reload,
        move |s: &mut State| {
            if let Some(preview) = s.preview.sessions.get_mut(&session_id) {
                &mut preview.address
            } else {
                &mut s.rejected_edit
            }
        },
        submit_address,
        controls,
        close,
    );
    let content = if let Some(error) = entry.error.as_deref() {
        rune_theme_codenomad::feedback::error_banner("web-preview-error", error)
    } else if entry.loading {
        theme::status_card(t("rune.loading"), Some(&entry.target_url), Vec::new())
    } else if !entry.can_navigate_resolved() {
        theme::status_card(
            t("sessionPreview.title"),
            Some(t("rune.connect_error")),
            Vec::new(),
        )
    } else if let Some(reason) = detached.platform.unavailable_key() {
        let open = (!entry.restricted && previews::is_allowed_url(&entry.target_url)).then(|| {
            layout::button_tx(t("remoteAccess.address.open"), false, open_external)
                .key("web-preview-open-external-fallback")
        });
        theme::status_card(
            t("sessionPreview.title"),
            Some(t(reason)),
            open.into_iter().collect(),
        )
    } else {
        rune::el()
    };
    theme::viewport_shell(toolbar, strip, None, content, measure)
}
