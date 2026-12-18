//! Floating preview window lifecycle, dock/redock transfers, sync, and polling.
use super::super::{
    PreviewHost, ViewKind, active_backend, active_session_id, active_tab_key, native_browser_hold,
    release_session_owner,
};
use super::{Detached, Transfer, window_shown};
use crate::{State, strings::t};
use rune::{Tx, WindowHandle};
use rune_theme_codenomad::web_preview as theme;

const WINDOW_KEY: &str = "session-web-preview";
const DEFAULT_SIZE: (f32, f32) = (1024.0, 768.0);
const MIN_SIZE: (f32, f32) = (480.0, 360.0);

/// The main toolbar's toggle: moves the active session's preview into its own window.
pub(crate) fn detach_active(s: &mut State, tx: &mut Tx) {
    let Some(session_id) = active_session_id(s) else {
        return;
    };
    let tab_key = active_tab_key(s);
    if super::super::conflict_for_active(s).is_some()
        || !s.preview.sessions.contains_key(&session_id)
    {
        return;
    }
    redock(s, tx);
    if let Some(previous) = &mut s.preview.detached {
        if previous.pending == Some(Transfer::Redock) {
            previous.next_detach = Some((tab_key, session_id));
        }
        return;
    }
    let backend = native_browser_hold::target(s).filter(|b| b.session == session_id);
    s.preview
        .shown
        .remove(&(tab_key.clone(), session_id.clone()));
    s.preview.viewport_picker_scope = None;
    let mut platform = if s.preview.is_target(ViewKind::WebPreview, &session_id) {
        std::mem::take(&mut s.preview.platform)
    } else {
        s.preview.parked.remove(&session_id).unwrap_or_default()
    };
    platform.hide();
    let docked_bounds = s.preview.viewport_bounds.take();
    let locale = crate::settings::app_locale(s);
    let connection = active_backend(s);
    let workspace_id = s
        .screen
        .launcher()
        .and_then(|l| l.project.as_ref().map(|p| p.id.clone()))
        .or_else(|| backend.as_ref().map(|b| b.workspace.clone()))
        .or_else(|| connection.as_ref().map(|b| b.workspace.clone()));
    let (window, title_locale) = match &s.preview.detached_window {
        Some(window) if !window.is_closed() => {
            window.open();
            window.focus();
            (window.clone(), None)
        }
        _ => {
            let title =
                crate::strings::with_locale(locale, || t("sessionPreview.title").to_owned());
            let wake = s.wake.clone();
            let main = s.preview.window.as_ref();
            #[cfg(target_os = "windows")]
            let on_created: Option<Box<dyn FnOnce(WindowHandle) + Send + 'static>> = main
                .and_then(|main| rune_theme_codenomad::web_preview::win32_hwnd(main).ok())
                .map(|owner| {
                    Box::new(move |window: WindowHandle| {
                        if let Ok(child) = rune_theme_codenomad::web_preview::win32_hwnd(&window) {
                            use codenomad_desktop_webview::ParentWindow::Win32;
                            let _ = codenomad_desktop_webview::set_window_owner(
                                Win32(child),
                                Win32(owner),
                            );
                        }
                    }) as Box<dyn FnOnce(WindowHandle) + Send + 'static>
                });
            #[cfg(not(target_os = "windows"))]
            let on_created: Option<Box<dyn FnOnce(WindowHandle) + Send + 'static>> = None;
            let spec = theme::floating_window_spec(
                WINDOW_KEY,
                title,
                DEFAULT_SIZE,
                MIN_SIZE,
                main,
                super::view,
                move |_| wake(),
                |s: &mut State, visible, _| {
                    if let Some(detached) = &mut s.preview.detached {
                        detached.visible = visible;
                    }
                    super::super::sync(s);
                },
                closed,
                on_created,
            );
            let window = tx.open_shared_window(spec);
            s.preview.detached_bounds = None;
            s.preview.detached_window = Some(window.clone());
            (window, Some(locale))
        }
    };
    s.preview.detached = Some(Detached {
        session_id,
        tab_key,
        workspace_id,
        window,
        visible: true,
        docked_bounds,
        pending: platform.webview().is_some().then_some(Transfer::Detach),
        next_detach: None,
        platform,
        connection,
        hold_live: backend.is_some(),
        backend,
        title_locale,
        viewport_picker_open: false,
    });
    super::super::sync(s);
    tx.instant();
}

/// Returns the floating preview to its tab in the main window (the pressed toggle, or the
/// session header's preview toggle).
pub(crate) fn redock(s: &mut State, tx: &mut Tx) {
    let Some(detached) = s.preview.detached.as_mut() else {
        return;
    };
    if detached.pending != Some(Transfer::Detach) && detached.platform.webview().is_some() {
        if detached.platform.unavailable_key().is_some() {
            // Initialization failed: there is no live document to transfer.
            detached.platform.close();
            if let Some(entry) = s.preview.sessions.get_mut(&detached.session_id) {
                entry.error = None;
            }
        } else if !detached.platform.document().ready
            || detached.platform.document().geometry_held()
        {
            detached.pending = Some(Transfer::Redock);
            tx.instant();
            return;
        } else {
            detached.pending = None;
            if detached
                .platform
                .transfer_to(s.preview.window.as_ref())
                .is_err()
            {
                return;
            }
        }
    }
    return_to_tab(s);
    if let Some(main) = &s.preview.window {
        main.focus();
    }
    super::super::sync(s);
    tx.instant();
}

/// Park by owner, not by whatever session happens to be selected. Main-window
/// sync promotes the guest immediately only when its tab is actually showing.
fn return_to_tab(s: &mut State) {
    let Some(detached) = s.preview.detached.take() else {
        return;
    };
    detached.window.hide();
    // A failed or cancelled detach may precede the next frame, in which
    // case the unchanged docked rectangle will not be measured again.
    if detached.pending == Some(Transfer::Detach)
        && active_tab_key(s) == detached.tab_key
        && active_session_id(s).as_deref() == Some(&detached.session_id)
        && s.preview.viewport_bounds.is_none()
    {
        s.preview.viewport_bounds = detached.docked_bounds;
    }
    s.preview
        .shown
        .insert((detached.tab_key, detached.session_id.clone()));
    // A pending or failed proxy load may have only a logical history entry.
    // Keep that entry in sessions without evicting a live page for an empty slot.
    if detached.platform.is_native_active() || detached.platform.document().ready {
        s.preview
            .parked
            .redock(detached.session_id, detached.platform);
    }
}

/// Removes the floating preview without touching ownership, and hides its window.
pub(in crate::preview) fn take(s: &mut State) -> Option<Detached> {
    let mut detached = s.preview.detached.take()?;
    detached.window.hide();
    detached.platform.close();
    Some(detached)
}

/// The person closed the window: that closes the preview, like the toolbar's close button.
pub(in crate::preview) fn closed(s: &mut State, tx: &mut Tx) {
    if s.preview
        .detached
        .as_ref()
        .is_some_and(|d| d.window.failure().is_some())
    {
        // Rune reports an unsuccessful first open through on_close before the next poll.
        return_to_tab(s);
    } else if let Some(detached) = take(s) {
        release_session_owner(s, &detached.session_id, &detached.tab_key);
    }
    super::super::sync(s);
    tx.instant();
}

pub(in crate::preview) fn sync(s: &mut State) {
    let zoom = rune_theme_codenomad::shell::clamp_zoom(s.ui_zoom);
    let wake = s.wake.clone();
    let Some(shown) = s.preview.detached.as_ref().map(|d| window_shown(s, d)) else {
        return;
    };
    let Some(detached) = &mut s.preview.detached else {
        return;
    };
    if detached.pending == Some(Transfer::Detach) {
        return;
    }
    let target = s
        .preview
        .sessions
        .get(&detached.session_id)
        .filter(|entry| entry.can_navigate_resolved())
        .map(|entry| (entry.resolved_url.clone(), entry.restricted));
    let (Some((url, restricted)), true) = (target, detached.window.is_ready()) else {
        detached.platform.hide();
        return;
    };
    let key = (ViewKind::WebPreview, detached.session_id.clone());
    if detached.platform.active_key() != Some(&key)
        && let Some(entry) = s.preview.sessions.get_mut(&detached.session_id)
    {
        entry.native_history_known = false;
        entry.native_restore = Some(entry.history.clone());
    }
    let preset = s
        .preview
        .sessions
        .get(&detached.session_id)
        .map(|entry| entry.viewport)
        .unwrap_or_default();
    detached.platform.ensure(
        Some(&detached.window),
        key,
        &url,
        restricted,
        None,
        preset,
        wake,
    );
    let entry = s.preview.sessions.get(&detached.session_id);
    detached
        .platform
        .set_site(entry.and_then(super::super::SessionPreview::site));
    let error = entry.is_some_and(|entry| entry.error.is_some());
    let bounds = s
        .preview
        .detached_bounds
        .map(|rect| rect.map(|value| value * zoom));
    let visible = shown && !error && bounds.is_some();
    detached
        .platform
        .sync_geometry(Some(&detached.window), bounds, visible, preset);
    detached.platform.ensure_hidden_bounds(preset);
}

pub(in crate::preview) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(detached) = &mut s.preview.detached else {
        return false;
    };
    let session_id = detached.session_id.clone();
    let mut events = detached.platform.poll_events();
    let mut changed = !events.is_empty();
    if detached.pending.is_some() && detached.platform.unavailable_key().is_some() {
        // The failed controller is retired by the transfer. Its error must not
        // cover the replacement document in the main window.
        events.clear();
    }
    // Let an already aimed pointer action finish against its original viewport.
    // Moving the child earlier could resize the page between hit test and press.
    if detached.pending.is_some() && detached.platform.document().geometry_held() {
        tx.wake_after(std::time::Duration::from_millis(16));
    } else if detached.pending == Some(Transfer::Redock) {
        if detached.platform.document().ready
            || detached.platform.unavailable_key().is_some()
            || detached.platform.webview().is_none()
        {
            let next = detached.next_detach.take();
            redock(s, tx);
            if s.preview.detached.is_none()
                && let Some((tab, session)) = next
                && active_tab_key(s) == tab
                && active_session_id(s).as_deref() == Some(&session)
                && super::super::is_showing_for_active_session(s)
            {
                detach_active(s, tx);
            }
            changed = true;
        }
    } else if detached.pending == Some(Transfer::Detach) {
        // The controller and the floating window can become ready in either order.
        let failed = detached.window.is_closed()
            || detached.window.failure().is_some()
            || detached.platform.unavailable_key().is_some();
        // A history fallback can retire the guest while the window opens. With
        // nothing left to move, let sync create the requested history entry.
        if failed
            || detached.platform.webview().is_none()
            || (detached.window.is_ready() && detached.platform.document().ready)
        {
            if failed
                || detached
                    .platform
                    .transfer_to(Some(&detached.window))
                    .is_err()
            {
                return_to_tab(s);
            } else {
                detached.pending = None;
            }
            changed = true;
            tx.instant();
        } else {
            tx.wake_after(std::time::Duration::from_millis(50));
        }
    }
    super::super::apply_session_events(s, &session_id, events, tx);
    changed
}
