use super::{
    Inner, PlatformWebView, TAURI_SHARED_BROWSER_ARGS, diagnostics,
    env::{build_environment_options, system_ui_language},
    handlers::permission_state,
    lifecycle::{attach_controller, take_controller_init_config},
};
use crate::{PendingOps, ViewKind, WebViewEvent};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};
use webview2_com::{
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PERMISSION_KIND, COREWEBVIEW2_PERMISSION_STATE_DEFAULT,
        COREWEBVIEW2_PERMISSION_STATE_DENY, COREWEBVIEW2_SCROLLBAR_STYLE,
        COREWEBVIEW2_SCROLLBAR_STYLE_DEFAULT, ICoreWebView2EnvironmentOptions,
        ICoreWebView2EnvironmentOptions2, ICoreWebView2EnvironmentOptions6,
        ICoreWebView2EnvironmentOptions8,
    },
    take_pwstr,
};
use windows_core::{Interface, PWSTR};

#[test]
fn permission_state_matches_tauri_policy() {
    for kind in -1..=25 {
        assert_eq!(
            permission_state(COREWEBVIEW2_PERMISSION_KIND(kind)),
            if (5..=13).contains(&kind) {
                COREWEBVIEW2_PERMISSION_STATE_DEFAULT
            } else {
                COREWEBVIEW2_PERMISSION_STATE_DENY
            }
        );
    }
}

#[test]
fn webview2_environment_options_match_tauri_for_concurrent_shared_v1_coexistence() {
    let opts: ICoreWebView2EnvironmentOptions = build_environment_options().into();
    let mut raw_args = PWSTR::null();
    // SAFETY: `opts` is a locally constructed COM options object.
    unsafe { opts.AdditionalBrowserArguments(&mut raw_args) }.unwrap();
    assert_eq!(take_pwstr(raw_args), TAURI_SHARED_BROWSER_ARGS);

    let mut raw_lang = PWSTR::null();
    unsafe { opts.Language(&mut raw_lang) }.unwrap();
    assert_eq!(take_pwstr(raw_lang), system_ui_language());

    let mut sso = windows_core::BOOL(1);
    unsafe { opts.AllowSingleSignOnUsingOSPrimaryAccount(&mut sso) }.unwrap();
    assert!(!sso.as_bool());

    let opts2: ICoreWebView2EnvironmentOptions2 = opts.cast().unwrap();
    let mut exclusive = windows_core::BOOL(1);
    unsafe { opts2.ExclusiveUserDataFolderAccess(&mut exclusive) }.unwrap();
    assert!(!exclusive.as_bool());

    let opts6: ICoreWebView2EnvironmentOptions6 = opts.cast().unwrap();
    let mut extensions = windows_core::BOOL(1);
    unsafe { opts6.AreBrowserExtensionsEnabled(&mut extensions) }.unwrap();
    assert!(!extensions.as_bool());

    let opts8: ICoreWebView2EnvironmentOptions8 = opts.cast().unwrap();
    let mut scrollbar = COREWEBVIEW2_SCROLLBAR_STYLE(99);
    unsafe { opts8.ScrollBarStyle(&mut scrollbar) }.unwrap();
    assert_eq!(scrollbar, COREWEBVIEW2_SCROLLBAR_STYLE_DEFAULT);
}

fn test_inner() -> (Rc<RefCell<Inner>>, Rc<Cell<bool>>) {
    let disposed = Rc::new(Cell::new(false));
    let inner = Rc::new(RefCell::new(Inner {
        kind: ViewKind::WebPreview,
        restricted: false,
        disposed: Rc::clone(&disposed),
        allow_next_offline_load: false,
        controller: None,
        webview: None,
        environment: None,
        owner_hwnd: 0,
        pending: PendingOps::default(),
        initial_cookies: Vec::new(),
        allowed_sidecar_scope: None,
        last_bounds: None,
        on_screen: false,
        last_visible: None,
        current_origin: None,
        navigation: None,
        history_pending: false,
        diagnostics: diagnostics::Buffer::new(),
        events: VecDeque::new(),
        popups: Vec::new(),
        wake: std::sync::Arc::new(|| {}),
    }));
    (inner, disposed)
}

#[test]
fn a_synthetic_location_update_does_not_release_the_pending_cdp_index() {
    let (inner, disposed) = test_inner();
    let host = PlatformWebView {
        popup: None,
        inner: inner.clone(),
        disposed,
        mobile: Rc::default(),
        comment_world: Rc::default(),
    };
    inner.borrow_mut().history_pending = true;
    inner.borrow_mut().push_event(WebViewEvent::HistoryChanged {
        can_go_back: true,
        can_go_forward: true,
    });
    let received = Rc::new(Cell::new(false));
    let tick = received.clone();
    host.page_op(
        crate::PageOp::History { capture: false },
        None,
        Box::new(move |result| {
            let position: serde_json::Value = serde_json::from_str(&result.unwrap()).unwrap();
            assert_eq!(position["pending"], true);
            assert!(position["current"].is_null());
            tick.set(true);
        }),
    )
    .unwrap();
    assert!(received.get());
}

#[test]
fn take_controller_init_config_closes_controller_on_borrow_conflict_and_disposed() {
    let (inner, disposed) = test_inner();
    let mut closed = Vec::new();

    // Active borrow causes try_borrow_mut() -> Err(_): must close controller without panicking.
    {
        let _held = inner.borrow();
        let result = take_controller_init_config(&inner, "ctrl_borrowed", |c| closed.push(c));
        assert!(result.is_none());
    }
    assert_eq!(closed, vec!["ctrl_borrowed"]);

    // Happy path returns controller & config without closing.
    let taken = take_controller_init_config(&inner, "ctrl_ok", |c| closed.push(c));
    assert!(matches!(
        taken,
        Some(("ctrl_ok", ViewKind::WebPreview, false, _, _))
    ));
    assert_eq!(closed, vec!["ctrl_borrowed"]);

    // Disposed inner closes controller immediately with no RefCell borrow held.
    disposed.set(true);
    let result = take_controller_init_config(&inner, "ctrl_disposed", |c| {
        assert!(
            inner.try_borrow_mut().is_ok(),
            "close must run after RefMut<Inner> is dropped"
        );
        closed.push(c);
    });
    assert!(result.is_none());
    assert_eq!(closed, vec!["ctrl_borrowed", "ctrl_disposed"]);
}

#[test]
fn attach_controller_closes_controller_on_borrow_conflict_and_disposed() {
    let (inner, disposed) = test_inner();
    let mut stored: Option<&'static str> = None;
    let mut closed = Vec::new();

    // Active mutable borrow causes try_borrow_mut() -> Err(_): must close controller without panicking.
    {
        let _held = inner.borrow_mut();
        let attached = attach_controller(
            &inner,
            "ctrl_borrowed",
            |_guard, c| stored.replace(c),
            |c| closed.push(c),
        );
        assert!(!attached);
    }
    assert_eq!(stored, None);
    assert_eq!(closed, vec!["ctrl_borrowed"]);

    // Happy path attaches controller and sets last_visible = Some(false).
    let attached = attach_controller(
        &inner,
        "ctrl_first",
        |_guard, c| stored.replace(c),
        |c| closed.push(c),
    );
    assert!(attached);
    assert_eq!(stored, Some("ctrl_first"));
    assert_eq!(inner.borrow().last_visible, Some(false));
    assert_eq!(closed, vec!["ctrl_borrowed"]);

    // Replacing an already-attached controller closes the displaced one after dropping RefMut.
    let attached = attach_controller(
        &inner,
        "ctrl_second",
        |_guard, c| stored.replace(c),
        |c| {
            assert!(
                inner.try_borrow_mut().is_ok(),
                "displaced close must run after RefMut<Inner> is dropped"
            );
            closed.push(c);
        },
    );
    assert!(attached);
    assert_eq!(stored, Some("ctrl_second"));
    assert_eq!(closed, vec!["ctrl_borrowed", "ctrl_first"]);

    // Disposed inner closes the incoming controller after dropping RefMut without storing it.
    disposed.set(true);
    let attached = attach_controller(
        &inner,
        "ctrl_disposed",
        |_guard, c| stored.replace(c),
        |c| {
            assert!(
                inner.try_borrow_mut().is_ok(),
                "disposed close must run after RefMut<Inner> is dropped"
            );
            closed.push(c);
        },
    );
    assert!(!attached);
    assert_eq!(stored, Some("ctrl_second"));
    assert_eq!(closed, vec!["ctrl_borrowed", "ctrl_first", "ctrl_disposed"]);
}

#[test]
fn close_while_inner_borrowed_marks_disposed_without_panicking() {
    let (inner, disposed) = test_inner();
    let mobile = Rc::default();
    let mut view = PlatformWebView {
        popup: None,
        inner: Rc::clone(&inner),
        disposed: Rc::clone(&disposed),
        mobile: Rc::clone(&mobile),
        comment_world: Rc::default(),
    };

    // Re-entrant close while inner and mobile are borrowed must not panic and must flip disposed.
    {
        let _inner_guard = inner.borrow_mut();
        let _mobile_guard = mobile.borrow_mut();
        view.close();
    }
    assert!(disposed.get());
    assert!(inner.borrow().is_disposed());

    // Any controller callback finishing after that close must immediately close its controller.
    let mut closed = Vec::new();
    let attached = attach_controller(&inner, "ctrl_late", |_guard, _c| None, |c| closed.push(c));
    assert!(!attached);
    assert_eq!(closed, vec!["ctrl_late"]);
}

#[test]
fn supports_popups_only_for_live_direct_web_preview() {
    let (inner, disposed) = test_inner();
    let view = PlatformWebView {
        popup: None,
        inner: Rc::clone(&inner),
        disposed: Rc::clone(&disposed),
        mobile: Rc::default(),
        comment_world: Rc::default(),
    };
    assert!(view.supports_popups());
    assert!(view.take_popups().is_empty());
    assert!(!view.popup_closed());

    // Another computer's preview too: the application decides which of its pages may use it.
    inner.borrow_mut().restricted = true;
    assert!(view.supports_popups());
    inner.borrow_mut().restricted = false;

    inner.borrow_mut().allowed_sidecar_scope = Some(("https://sidecar.test".into(), "/app".into()));
    assert!(!view.supports_popups());
    inner.borrow_mut().allowed_sidecar_scope = None;

    inner.borrow_mut().kind = ViewKind::SideCar;
    assert!(!view.supports_popups());
    inner.borrow_mut().kind = ViewKind::OfflineHtml;
    assert!(!view.supports_popups());
    inner.borrow_mut().kind = ViewKind::WebPreview;
    assert!(view.supports_popups());

    disposed.set(true);
    assert!(!view.supports_popups());
    assert!(view.popup_closed());
}
