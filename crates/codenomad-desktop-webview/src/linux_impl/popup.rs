use super::{
    Inner,
    signals::{connect_signals, load_tab_in_place},
};
use crate::{ViewKind, extract_origin};
use gtk::prelude::*;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
    time::{Duration, Instant},
};
use webkit2gtk::{
    LoadEvent, UserContentInjectedFrames, UserContentManager, UserContentManagerExt, UserScript,
    UserScriptInjectionTime, WebView, WebViewExt, WindowPropertiesExt,
};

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

pub(super) fn create(
    opener: &WebView,
    parent: &Rc<RefCell<Inner>>,
    uri: String,
    origin: Option<String>,
) -> Option<gtk::Widget> {
    let owner = opener.toplevel()?.downcast::<gtk::Window>().ok()?;
    let pump = parent.try_borrow().ok()?.popup_pump.clone();
    let child = WebView::builder()
        .related_view(opener)
        .user_content_manager(&opener.user_content_manager()?)
        .settings(&WebViewExt::settings(opener)?)
        .build();
    let state = Rc::new(RefCell::new(Inner {
        kind: ViewKind::WebPreview,
        restricted: false,
        disposed: false,
        allow_next_offline_load: false,
        load_failed: false,
        history_flags: (false, false),
        popup_pump: pump.clone(),
        allowed_sidecar_scope: None,
        current_origin: origin,
        pending_initial_url: None,
        cookies_pending: 0,
        last_bounds: None,
        last_visible: None,
        events: VecDeque::new(),
        wake: std::sync::Arc::new(|| {}),
    }));
    connect_signals(&state, &child.context()?, &child, true);
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_transient_for(Some(&owner));
    window.set_destroy_with_parent(true);
    window.add(&child);
    // Include the interval between `create` and `ready-to-show`, even for a tab candidate.
    pump.windows.set(pump.windows.get() + 1);
    window.connect_destroy(move |_| {
        pump.windows.set(pump.windows.get() - 1);
        pump.last_close.set(Some(Instant::now()));
        if let Ok(mut state) = state.try_borrow_mut() {
            state.disposed = true;
        }
    });
    let host = window.downgrade();
    child.connect_close(move |_| {
        if let Some(window) = host.upgrade() {
            window.close();
        }
    });
    let host = window.downgrade();
    child.connect_load_changed(move |view, event| {
        if event == LoadEvent::Committed
            && let Some(window) = host.upgrade()
        {
            let origin = view.uri().as_deref().and_then(extract_origin);
            window.set_title(origin.as_deref().unwrap_or_default());
        }
    });

    // WebKitGTK supplies the features only after `create` returns a related view.
    let host = window.downgrade();
    let opener = opener.downgrade();
    let parent = Rc::downgrade(parent);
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
                let width = if rect.width() > 0 { rect.width() } else { 600 };
                let height = if rect.height() > 0 {
                    rect.height()
                } else {
                    800
                };
                window.set_default_size(width.clamp(240, 1600), height.clamp(160, 1200));
                window.show_all();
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
