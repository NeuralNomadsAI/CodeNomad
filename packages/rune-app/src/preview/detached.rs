//! A session's Web preview in its own window owned by the main window. It stays bound to its
//! session (and remains that session's browser-automation target) while the main window shows
//! any conversation; closing the window closes the preview.
//!
//! One window serves the whole run (`keep_running`): docking the preview back hides it, so
//! `on_close` distinguishes a failed first open from the person closing it.
use super::{
    MAIN_WINDOW_ID, PlatformHost, ViewKind, active_backend, active_session_id, active_tab_key,
    cancel_session_proxy_flight, cleanup_proxy_token, native_browser_hold, needs_backend_proxy,
    start_proxy_preview_on, take_entry_proxy_token,
};
use crate::{State, backend::Backend, strings::t};
use codenomad_client::previews;
use rune::{Cx, El, TextEdit, Tx, WindowHandle};
use rune_theme_codenomad::web_preview as theme;

const WINDOW_KEY: &str = "session-web-preview";
const DEFAULT_SIZE: (f32, f32) = (1024.0, 768.0);
const MIN_SIZE: (f32, f32) = (480.0, 360.0);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Transfer {
    Detach,
    Redock,
}

pub(crate) struct Detached {
    pub(super) session_id: String,
    pub(super) tab_key: String,
    workspace_id: Option<String>,
    window: WindowHandle,
    visible: bool,
    docked_bounds: Option<[f32; 4]>,
    pub(super) platform: PlatformHost,
    /// Until the destination and controller are ready the guest keeps its old parent.
    pending: Option<Transfer>,
    next_detach: Option<(String, String)>,
    /// The tab's connection when detaching: navigation and proxying keep using it whatever tab
    /// the main window shows.
    connection: Option<Backend>,
    /// The local binding captured when detaching: the agent keeps this session's browser while
    /// the main window shows another conversation.
    backend: Option<Backend>,
    /// The tab last confirmed that binding's authority.
    hold_live: bool,
    title_locale: Option<&'static str>,
    pub(super) viewport_picker_open: bool,
}

impl Detached {
    pub(super) fn waiting_for_window(&self) -> bool {
        self.visible && !self.window.is_ready() && self.platform.unavailable_key().is_none()
    }
}

/// The floating window hosts a live native view that is currently shown on screen.
#[cfg(any(test, target_os = "linux", target_os = "macos"))]
pub(super) fn is_native_visible(s: &State) -> bool {
    s.preview.detached.as_ref().is_some_and(|d| {
        d.platform.is_native_active() && window_shown(s, d) && d.platform.document().visible
    })
}

pub(crate) fn is_detached(s: &State, session_id: &str) -> bool {
    s.preview
        .detached
        .as_ref()
        .is_some_and(|d| d.session_id == session_id)
}

/// `tab_key` owns the floating preview of `session_id`.
pub(super) fn is_detached_from(s: &State, session_id: &str, tab_key: &str) -> bool {
    s.preview
        .detached
        .as_ref()
        .is_some_and(|d| d.session_id == session_id && d.tab_key == tab_key)
}

/// Raises the floating window showing `session_id`, if any.
pub(super) fn focus(s: &State, session_id: &str) -> bool {
    let Some(detached) = s
        .preview
        .detached
        .as_ref()
        .filter(|d| d.session_id == session_id)
    else {
        return false;
    };
    detached.window.open();
    detached.window.focus();
    true
}

/// The main toolbar's toggle: moves the active session's preview into its own window.
pub(crate) fn detach_active(s: &mut State, tx: &mut Tx) {
    if rune_theme_codenomad::automation::refuse_native_activation(
        "Automation cannot open the separate Web preview window",
    ) {
        return;
    }
    let Some(session_id) = active_session_id(s) else {
        return;
    };
    let tab_key = active_tab_key(s);
    if super::conflict_for_active(s).is_some() || !s.preview.sessions.contains_key(&session_id) {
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
                view,
                move |_| wake(),
                |s: &mut State, visible, _| {
                    if let Some(detached) = &mut s.preview.detached {
                        detached.visible = visible;
                    }
                    super::sync(s);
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
    super::sync(s);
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
    super::sync(s);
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

#[test]
fn rollback_before_layout_restores_the_original_docked_rectangle() {
    let mut s = crate::init();
    s.screen = crate::Screen::Chat { launcher: None };
    let id = "direct-session";
    s.preview.sessions.insert(
        id.into(),
        super::SessionPreview::new(super::DEFAULT_PREVIEW_URL.into(), false),
    );
    let bounds = [20.0, 60.0, 800.0, 500.0];
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (960.0, 640.0),
        rune::Env::new(true, 1.0),
    );
    rt.update(super::toggle_active_session);
    rt.state.preview.viewport_bounds = Some(bounds);
    rt.update(detach_active);
    let detached = rt.state.preview.detached.as_mut().unwrap();
    // Headless Rune creates no OS controller; simulate its wait for the new window.
    detached.pending = Some(Transfer::Detach);
    rt.update(redock);
    assert_eq!(rt.state.preview.viewport_bounds, Some(bounds));
    assert!(super::is_showing_for_active_session(&rt.state));
}

/// Removes the floating preview without touching ownership, and hides its window.
pub(super) fn take(s: &mut State) -> Option<Detached> {
    let mut detached = s.preview.detached.take()?;
    detached.window.hide();
    detached.platform.close();
    Some(detached)
}

/// The person closed the window: that closes the preview, like the toolbar's close button.
pub(super) fn closed(s: &mut State, tx: &mut Tx) {
    if s.preview
        .detached
        .as_ref()
        .is_some_and(|d| d.window.failure().is_some())
    {
        // Rune reports an unsuccessful first open through on_close before the next poll.
        return_to_tab(s);
    } else if let Some(detached) = take(s) {
        release(s, &detached.session_id, &detached.tab_key);
    }
    super::sync(s);
    tx.instant();
}

fn release(s: &mut State, session_id: &str, tab_key: &str) {
    if !s
        .preview
        .owners
        .release_session_owner(session_id, MAIN_WINDOW_ID, tab_key)
    {
        return;
    }
    cancel_session_proxy_flight(s, session_id);
    if let Some(entry) = s.preview.sessions.get_mut(session_id) {
        entry.loading = false;
        if let Some((token, backend)) = take_entry_proxy_token(entry) {
            cleanup_proxy_token(backend, token);
        }
        if entry.restricted {
            entry.resolved_url.clear();
        }
    }
}

fn minimized(window: &WindowHandle) -> bool {
    window
        .placement()
        .is_some_and(|placement| placement.minimized)
}

/// The floating window itself is on screen. Windows hides an owned window while its owner is
/// minimized without reporting it minimized.
fn window_shown(s: &State, detached: &Detached) -> bool {
    let owner_hidden = cfg!(target_os = "windows") && super::window_minimized(s);
    detached.visible && detached.window.is_ready() && !minimized(&detached.window) && !owner_hidden
}

/// True while the floating window shows `session_id`'s ready page to the person.
pub(super) fn showing(s: &State, session_id: &str) -> bool {
    s.preview.detached.as_ref().is_some_and(|d| {
        let document = d.platform.document();
        d.session_id == session_id
            && window_shown(s, d)
            && document.visible
            && document.ready
            && d.platform.active_key() == Some(&(ViewKind::WebPreview, session_id.to_owned()))
    })
}

pub(super) fn sync(s: &mut State) {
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
        .set_site(entry.and_then(super::SessionPreview::site));
    let error = entry.is_some_and(|entry| entry.error.is_some());
    let bounds = s
        .preview
        .detached_bounds
        .map(|rect| rect.map(|value| value * zoom));
    let visible = shown && !error && !detached.viewport_picker_open && bounds.is_some();
    detached
        .platform
        .sync_geometry(Some(&detached.window), bounds, visible, preset);
    detached.platform.ensure_hidden_bounds(preset);
}

enum Authority {
    Close,
    Suspend,
    Keep,
    Update {
        backend: Option<Backend>,
        live: bool,
        connection: Option<Backend>,
    },
}

fn owner_tab_left_project(s: &State, detached: &Detached) -> bool {
    match detached.workspace_id.as_deref() {
        Some(ws_id) => {
            if s.screen.launcher().is_some_and(|l| {
                l.project.as_ref().map(|project| project.id.as_str()) != Some(ws_id)
            }) {
                return true;
            }
            s.files
                .as_ref()
                .is_some_and(|ui| ui.stopped && ui.workspace_id() == ws_id)
        }
        None => s.screen.is_launcher(),
    }
}

fn inactive_server_unauthenticated(s: &State, detached: &Detached) -> bool {
    let Some(confirmed) = detached.backend.as_ref() else {
        return false;
    };
    let Some(launcher) = s.screen.launcher() else {
        return false;
    };
    let same_server = launcher.connection.as_ref().is_some_and(|conn| {
        conn.client.same_connection(&confirmed.client) || conn.base == confirmed.base
    }) || (launcher.local_connection()
        && codenomad_client::http::is_loopback_http_url(&confirmed.base));
    same_server && (launcher.authentication_required || launcher.connection.is_none())
}

/// Keeps the floating session's browser hold on the binding last confirmed for it, revalidated
/// while its tab is the active one: the tab's binding for the session confirms (or reacquires)
/// it, the same connection showing another conversation keeps it, lost authority (offline,
/// reconnecting, unauthenticated, another connection) suspends it, and leaving or stopping the
/// owning tab's project closes the floating preview.
pub(super) fn sync_authority(s: &mut State) {
    let current = authority(s);
    match current {
        Authority::Close => {
            if let Some(detached) = take(s) {
                release(s, &detached.session_id, &detached.tab_key);
            }
        }
        Authority::Suspend => {
            let Some(detached) = &mut s.preview.detached else {
                return;
            };
            detached.hold_live = false;
        }
        Authority::Update {
            backend,
            live,
            connection,
        } => {
            let Some(detached) = &mut s.preview.detached else {
                return;
            };
            detached.backend = backend;
            detached.hold_live = live;
            if let Some(connection) = connection {
                detached.connection = Some(connection);
            }
        }
        Authority::Keep => {}
    }
}

/// The floating binding's current authority from either its active tab or its inactive tab state.
fn authority(s: &State) -> Authority {
    let Some(detached) = s.preview.detached.as_ref() else {
        return Authority::Keep;
    };
    if detached.tab_key != active_tab_key(s) {
        return match crate::workspace::inactive_tab_hold_state(
            s,
            &detached.tab_key,
            detached.workspace_id.as_deref(),
        ) {
            crate::workspace::TabHoldState::Closed => Authority::Close,
            crate::workspace::TabHoldState::Suspended => Authority::Suspend,
            crate::workspace::TabHoldState::Live => {
                if inactive_server_unauthenticated(s, detached) {
                    Authority::Suspend
                } else {
                    Authority::Keep
                }
            }
        };
    }
    if owner_tab_left_project(s, detached) {
        return Authority::Close;
    }
    let matching_connection = active_backend(s).filter(|conn| {
        detached
            .workspace_id
            .as_deref()
            .is_none_or(|ws_id| conn.workspace == ws_id)
    });
    match native_browser_hold::target(s) {
        Some(binding) if binding.session == detached.session_id => Authority::Update {
            backend: Some(binding),
            live: true,
            connection: matching_connection,
        },
        Some(binding) => {
            let kept = detached.backend.as_ref().is_some_and(|confirmed| {
                confirmed.client.same_connection(&binding.client)
                    && confirmed.base == binding.base
                    && confirmed.workspace == binding.workspace
            });
            Authority::Update {
                backend: detached.backend.clone(),
                live: kept,
                connection: matching_connection,
            }
        }
        None => {
            let live = detached.backend.as_ref().is_some_and(|confirmed| {
                crate::workspace::browser_projects(s).any(|(key, backend)| {
                    key == detached.tab_key
                        && backend.workspace == confirmed.workspace
                        && backend.base == confirmed.base
                        && backend.client.same_connection(&confirmed.client)
                })
            });
            Authority::Update {
                backend: detached.backend.clone(),
                live,
                connection: matching_connection,
            }
        }
    }
}

/// The agent's binding for the floating session, judged at the moment a request is admitted
/// or answered, so authority lost earlier in the same turn refuses it.
pub(super) fn hold_target(s: &State) -> Option<Backend> {
    let detached = s.preview.detached.as_ref()?;
    match authority(s) {
        Authority::Close | Authority::Suspend => None,
        Authority::Update { backend, live, .. } => backend.filter(|_| live),
        Authority::Keep => detached.backend.clone().filter(|_| detached.hold_live),
    }
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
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
                && super::is_showing_for_active_session(s)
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
    super::apply_session_events(s, &session_id, events, tx);
    changed
}

fn connection(s: &State) -> Option<Backend> {
    s.preview.detached.as_ref()?.connection.clone()
}

/// Navigates the floating view, as `open_session_preview` does for the main window.
pub(super) fn navigate(s: &mut State, url: &str, tx: &mut Tx) {
    let Some(session_id) = s.preview.detached.as_ref().map(|d| d.session_id.clone()) else {
        return;
    };
    let connection = connection(s);
    let is_remote = connection.as_ref().is_some_and(needs_backend_proxy);
    let Some(entry) = s.preview.sessions.get_mut(&session_id) else {
        return;
    };
    entry.error = None;
    entry.target_url = url.to_owned();
    entry.address = TextEdit::new(url);
    entry.visit(url.to_owned());
    entry.restricted = is_remote;
    if is_remote {
        if let Some((token, backend)) = take_entry_proxy_token(entry) {
            cleanup_proxy_token(backend, token);
        }
        entry.resolved_url.clear();
        start_proxy_preview_on(s, &session_id, url, connection);
    } else {
        entry.resolved_url = url.to_owned();
        let failed = s
            .preview
            .detached
            .as_mut()
            .and_then(|d| d.platform.navigate(url).err());
        if let Some(key) = failed {
            let message =
                crate::strings::with_locale(crate::settings::app_locale(s), || t(key).to_owned());
            if let Some(entry) = s.preview.sessions.get_mut(&session_id) {
                entry.error = Some(message);
            }
        }
    }
    if let Some(detached) = &mut s.preview.detached {
        detached.viewport_picker_open = false;
    }
    super::sync(s);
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
    let Some(entry) = s.preview.sessions.get_mut(&detached.session_id) else {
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
            if forward {
                entry.history.forward();
                detached.platform.go_forward();
            } else {
                entry.history.back();
                detached.platform.go_back();
            }
            super::sync(s);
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
    navigate_history(s, &url, tx);
}

/// Shows a history entry without recording a new visit.
fn navigate_history(s: &mut State, url: &str, tx: &mut Tx) {
    let Some(session_id) = s.preview.detached.as_ref().map(|d| d.session_id.clone()) else {
        return;
    };
    let is_remote = connection(s).as_ref().is_some_and(needs_backend_proxy);
    let Some(entry) = s.preview.sessions.get_mut(&session_id) else {
        return;
    };
    entry.target_url = url.to_owned();
    entry.address = TextEdit::new(url);
    entry.error = None;
    entry.restricted = is_remote;
    if is_remote {
        if let Some((token, backend)) = take_entry_proxy_token(entry) {
            cleanup_proxy_token(backend, token);
        }
        entry.resolved_url.clear();
        start_proxy_preview_on(s, &session_id, url, connection(s));
    } else {
        entry.resolved_url = url.to_owned();
        if let Some(detached) = &mut s.preview.detached
            && detached.platform.active_key() == Some(&(ViewKind::WebPreview, session_id.clone()))
        {
            let _ = detached.platform.navigate(url);
        }
    }
    if let Some(detached) = &mut s.preview.detached {
        detached.viewport_picker_open = false;
    }
    super::sync(s);
    tx.instant();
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
    super::sync(s);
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
    super::sync(s);
}

pub(super) fn view(s: &State, cx: &mut Cx<State>) -> El {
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
    let mut overlays = Vec::new();
    let picker = super::viewport_picker::view_detached(
        entry,
        detached.viewport_picker_open,
        Some(&mut overlays),
    );
    let controls = [
        picker,
        Some(theme::detach_button(
            t("sessionPreview.redock"),
            true,
            redock,
        )),
    ]
    .into_iter()
    .flatten();
    use rune_theme_codenomad::window_control::{CloseKind, close_button};
    let close =
        close_button(CloseKind::Window, t("sessionPreview.close"), closed).key("web-preview-close");
    let session_id = detached.session_id.clone();
    let toolbar = theme::toolbar(
        t("sessionPreview.title"),
        compact,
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
            crate::components::button_tx(
                "web-preview-open-external-fallback",
                t("remoteAccess.address.open"),
                false,
                open_external,
            )
        });
        theme::status_card(
            t("sessionPreview.title"),
            Some(t(reason)),
            open.into_iter().collect(),
        )
    } else {
        rune::el()
    };
    let shell = theme::viewport_shell(toolbar, None, content, measure);
    rune_theme_codenomad::layout::with_overlays(shell, overlays)
}
