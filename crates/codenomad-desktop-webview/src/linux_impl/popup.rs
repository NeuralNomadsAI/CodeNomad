use super::{
    Inner, PlatformWebView, pump_glib_nonblocking,
    signals::{connect_signals, load_tab_in_place},
};
use crate::{ViewKind, Wake, WebViewError, WebViewEvent, extract_origin};
use gtk::prelude::*;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
    time::{Duration, Instant},
};
use webkit2gtk::{
    LoadEvent, SettingsExt, UserContentInjectedFrames, UserContentManager, UserContentManagerExt,
    UserScript, UserScriptInjectionTime, WebView, WebViewExt, WindowPropertiesExt,
};

const MAX_QUEUED_POPUPS: usize = 8;
const DEFAULT_AGENT_SIZE: (i32, i32) = (960, 720);

#[derive(Default)]
pub(super) struct Pump {
    windows: Cell<usize>,
    last_close: Cell<Option<Instant>>,
}

impl Pump {
    pub(super) fn active(&self) -> bool {
        // The opener's postMessage and window.closed updates can arrive after GTK destroy.
        self.windows.get() > 0
            || self
                .last_close
                .get()
                .is_some_and(|at| at.elapsed() < Duration::from_millis(200))
    }
}

pub(super) struct Window {
    window: gtk::Window,
    destroyed: Rc<Cell<bool>>,
    drawing: RefCell<Option<gtk::OffscreenWindow>>,
}

impl Window {
    pub(super) fn draw(&self, view: &WebView, active: bool) {
        if active {
            if self.destroyed.get() || self.window.is_visible() || self.drawing.borrow().is_some() {
                return;
            }
            // A widget needs a mapped GdkWindow for pointer events and a frame clock.
            let surface = gtk::OffscreenWindow::new();
            let (width, height) = self.window.default_size();
            surface.set_default_size(width, height);
            self.window.remove(view);
            surface.add(view);
            surface.show_all();
            self.drawing.replace(Some(surface));
        } else if let Some(surface) = self.drawing.take() {
            surface.hide();
            if !self.destroyed.get() {
                surface.remove(view);
                self.window.add(view);
            }
            // SAFETY: this container owns the view only if its popup closed.
            unsafe { surface.destroy() };
        }
    }

    pub(super) fn show(&self, view: &WebView, activate: bool) {
        self.draw(view, false);
        if !self.destroyed.get() {
            self.window.set_focus_on_map(activate);
            self.window.show_all();
            if activate {
                self.window.present();
            }
        }
    }

    pub(super) fn close(self, view: Option<WebView>) {
        let surface = self.drawing.take();
        if let Some(view) = view
            && (surface.is_some() || !self.destroyed.get())
        {
            view.stop_loading();
            view.hide();
        }
        if let Some(surface) = surface {
            // SAFETY: window.close() may already have destroyed the empty
            // top-level. The offscreen container still owns its WebView.
            unsafe { surface.destroy() };
        }
        if !self.destroyed.get() {
            // SAFETY: this host owns the popup container and its remaining child.
            unsafe { self.window.destroy() };
        }
    }
}

pub(super) fn install_feature_fallback(view: &WebView, manager: &UserContentManager) {
    if view
        .window_properties()
        .is_some_and(|p| !p.has_property("is-popup", None))
    {
        manager.add_script(&UserScript::new(
            include_str!("../webkit-popup.js"),
            UserContentInjectedFrames::AllFrames,
            UserScriptInjectionTime::Start,
            &[],
            &[],
        ));
    }
}

fn new_popup_inner(pump: Rc<Pump>, origin: Option<String>, wake: Wake) -> Rc<RefCell<Inner>> {
    Rc::new(RefCell::new(Inner {
        kind: ViewKind::WebPreview,
        restricted: false,
        direct: true,
        disposed: false,
        allow_next_offline_load: false,
        load_failed: false,
        agent_activation: Rc::default(),
        history_flags: (false, false),
        popup_pump: pump,
        allowed_sidecar_scope: None,
        current_origin: origin,
        pending_initial_url: None,
        cookies_pending: 0,
        last_bounds: None,
        last_visible: Some(false),
        events: VecDeque::new(),
        popups: Vec::new(),
        wake,
    }))
}

fn wire_popup_window(
    window: &gtk::Window,
    child: &WebView,
    state: &Rc<RefCell<Inner>>,
    pump: &Rc<Pump>,
    wake: &Wake,
) -> Rc<Cell<bool>> {
    window.add(child);
    let destroyed = Rc::new(Cell::new(false));
    // Include the interval between `create` and `ready-to-show`, even for a tab candidate.
    pump.windows.set(pump.windows.get() + 1);
    let destroy_flag = Rc::clone(&destroyed);
    let destroy_state = Rc::clone(state);
    let destroy_pump = Rc::clone(pump);
    let destroy_wake = wake.clone();
    window.connect_destroy(move |_| {
        if destroy_flag.replace(true) {
            return;
        }
        destroy_pump
            .windows
            .set(destroy_pump.windows.get().saturating_sub(1));
        destroy_pump.last_close.set(Some(Instant::now()));
        let nested = destroy_state
            .try_borrow_mut()
            .ok()
            .map(|mut s| {
                s.disposed = true;
                std::mem::take(&mut s.popups)
            })
            .unwrap_or_default();
        drop(nested);
        destroy_wake();
    });
    let host = window.downgrade();
    child.connect_close(move |_| {
        if let Some(window) = host.upgrade() {
            if window.is_realized() {
                window.close();
            } else {
                // SAFETY: unrealized popup container; gtk_window_close would be a no-op.
                unsafe { window.destroy() };
            }
        }
    });
    let host = window.downgrade();
    child.connect_load_changed(move |view, event| {
        if matches!(event, LoadEvent::Committed | LoadEvent::Finished)
            && let Some(window) = host.upgrade()
        {
            let title = view
                .title()
                .map(|t| t.to_string())
                .filter(|t| !t.is_empty())
                .or_else(|| view.uri().as_deref().and_then(extract_origin));
            window.set_title(title.as_deref().unwrap_or_default());
        }
    });
    destroyed
}

pub(super) fn create(
    opener: &WebView,
    parent: &Rc<RefCell<Inner>>,
    uri: String,
    origin: Option<String>,
) -> Option<gtk::Widget> {
    let (pump, wake, visible) = parent.try_borrow().ok().and_then(|g| {
        if g.disposed || !g.direct {
            None
        } else {
            Some((
                g.popup_pump.clone(),
                g.wake.clone(),
                g.last_visible == Some(true),
            ))
        }
    })?;
    let child = WebView::builder()
        .related_view(opener)
        .user_content_manager(&opener.user_content_manager()?)
        .settings(&WebViewExt::settings(opener)?)
        .build();
    let web_context = child.context()?;
    let state = new_popup_inner(pump.clone(), origin, wake.clone());
    connect_signals(&state, &web_context, &child, true);

    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    let destroyed = wire_popup_window(&window, &child, &state, &pump, &wake);

    // WebKitGTK supplies the features only after `create` returns a related view.
    let host = window.downgrade();
    let opener = opener.downgrade();
    let parent = Rc::downgrade(parent);
    let ready_state = Rc::clone(&state);
    let ready_destroyed = Rc::clone(&destroyed);
    let ready_wake = wake;
    child.connect_ready_to_show(move |view| {
        let Some(window) = host.upgrade() else { return };
        if let Some(features) = view.window_properties() {
            let rect = features.geometry();
            let popup = if features.has_property("is-popup", None) {
                features.property::<bool>("is-popup")
            } else {
                !features.is_toolbar_visible()
            };
            if popup {
                let Some(parent_rc) = parent.upgrade() else {
                    view.stop_loading();
                    // SAFETY: unshown container discarded because opener is already gone.
                    unsafe { window.destroy() };
                    return;
                };
                let can_attach = parent_rc
                    .try_borrow()
                    .is_ok_and(|g| !g.disposed && g.direct && g.popups.len() < MAX_QUEUED_POPUPS);
                if !can_attach {
                    view.stop_loading();
                    // SAFETY: unshown container discarded at popup cap or disposed parent.
                    unsafe { window.destroy() };
                    return;
                }
                let width = if rect.width() > 0 { rect.width() } else { 600 };
                let height = if rect.height() > 0 {
                    rect.height()
                } else {
                    800
                };
                window.set_default_size(width.clamp(240, 1600), height.clamp(160, 1200));
                if let Ok(mut guard) = ready_state.try_borrow_mut() {
                    guard.push_event(WebViewEvent::Ready);
                    if let Some(current) =
                        view.uri().map(|u| u.to_string()).filter(|u| !u.is_empty())
                    {
                        guard.push_event(WebViewEvent::SourceChanged(current));
                    }
                }
                let popup_view = PlatformWebView {
                    mobile: None,
                    history: RefCell::default(),
                    inner: Rc::clone(&ready_state),
                    webview: Some(view.clone()),
                    x11: None,
                    popup_window: Some(Window {
                        window,
                        destroyed: Rc::clone(&ready_destroyed),
                        drawing: RefCell::default(),
                    }),
                    _web_context: view.context(),
                };
                let mut pending = Some(popup_view);
                let pushed = parent_rc.try_borrow_mut().is_ok_and(|mut g| {
                    if !g.disposed && g.direct && g.popups.len() < MAX_QUEUED_POPUPS {
                        if let Some(view) = pending.take() {
                            g.popups.push((view, visible));
                            return true;
                        }
                    }
                    false
                });
                drop(pending);
                if pushed {
                    ready_wake();
                }
                return;
            }
        }
        view.stop_loading();
        // A tab candidate has never been realized, so gtk_window_close would do nothing.
        // SAFETY: this is our unshown container; no child is accessed after destruction.
        unsafe { window.destroy() };
        if let (Some(opener), Some(parent)) = (opener.upgrade(), parent.upgrade()) {
            load_tab_in_place(&opener, &parent, &uri);
        }
    });
    Some(child.upcast())
}

pub(super) fn open_agent_popup(
    parent: &PlatformWebView,
    url: &str,
    focus: bool,
) -> Result<PlatformWebView, WebViewError> {
    let (pump, wake) = parent
        .inner
        .try_borrow()
        .ok()
        .and_then(|g| {
            if g.disposed || !g.direct {
                None
            } else {
                Some((g.popup_pump.clone(), g.wake.clone()))
            }
        })
        .ok_or(WebViewError::RuntimeInitFailed)?;
    let web_context = parent
        ._web_context
        .clone()
        .or_else(|| parent.webview.as_ref().and_then(|v| v.context()))
        .ok_or(WebViewError::RuntimeInitFailed)?;
    let child = WebView::with_context(&web_context);
    let manager = child
        .user_content_manager()
        .ok_or(WebViewError::RuntimeInitFailed)?;
    manager.add_script(&UserScript::for_world(
        crate::webkit_history::SCRIPT,
        UserContentInjectedFrames::AllFrames,
        UserScriptInjectionTime::Start,
        "codenomad-browser",
        &[],
        &[],
    ));
    install_feature_fallback(&child, &manager);
    if let Some(settings) = WebViewExt::settings(&child) {
        settings.set_enable_developer_extras(true);
        settings.set_javascript_can_open_windows_automatically(false);
    }
    let state = new_popup_inner(pump.clone(), extract_origin(url), wake.clone());
    connect_signals(&state, &web_context, &child, true);

    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_default_size(DEFAULT_AGENT_SIZE.0, DEFAULT_AGENT_SIZE.1);
    let destroyed = wire_popup_window(&window, &child, &state, &pump, &wake);

    child.load_uri(url);
    let popup = Window {
        window,
        destroyed,
        drawing: RefCell::default(),
    };
    popup.show(&child, focus);
    if let Ok(mut guard) = state.try_borrow_mut() {
        guard.last_visible = Some(true);
        guard.push_event(WebViewEvent::Ready);
    }
    pump_glib_nonblocking(16);

    Ok(PlatformWebView {
        mobile: None,
        history: RefCell::default(),
        inner: state,
        webview: Some(child),
        x11: None,
        popup_window: Some(popup),
        _web_context: Some(web_context),
    })
}
