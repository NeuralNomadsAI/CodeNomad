use crate::{
    Bounds, CreateConfig, EmbeddedWebView, ParentWindow, PendingOps, ViewKind, Wake, WebViewError,
};
use std::{path::PathBuf, sync::Arc};

#[test]
fn bounds_validation_and_dpi_scaling_stay_safe() {
    assert_eq!(
        Bounds::from_logical([10.0, 20.0, 400.0, 300.0], 1.5),
        Some(Bounds {
            x: 15,
            y: 30,
            width: 600,
            height: 450,
        })
    );
    assert_eq!(Bounds::from_logical([0.0, 0.0, 0.0, 100.0], 1.0), None);
    assert_eq!(Bounds::from_logical([0.0, 0.0, 100.0, 100.0], 0.0), None);
    assert_eq!(
        Bounds::from_logical([f32::NAN, 0.0, 100.0, 100.0], 1.0),
        None
    );
    assert!(
        Bounds {
            x: 0,
            y: 0,
            width: Bounds::MAX_EXTENT + 1,
            height: 100
        }
        .validate()
        .is_err()
    );
}

#[test]
fn pending_ops_retain_latest_navigation_bounds_and_visibility() {
    let mut ops = PendingOps::default();
    assert!(!ops.visible);
    ops.queue_navigate("http://localhost:3000/first".into());
    ops.queue_navigate("http://localhost:3000/second".into());
    ops.set_bounds(
        Bounds {
            x: 10,
            y: 20,
            width: 800,
            height: 600,
        },
        2.0,
    );
    ops.set_visible(true);
    assert_eq!(
        ops.navigate_url.as_deref(),
        Some("http://localhost:3000/second")
    );
    assert!(ops.visible);
    assert_eq!(ops.bounds.unwrap().0.width, 800);
    assert_eq!(ops.bounds.unwrap().1, 2.0);
}

#[test]
fn invalid_parent_handle_fails_closed_without_creating_view() {
    let wake: Wake = Arc::new(|| {});
    let parent = if cfg!(target_os = "windows") {
        ParentWindow::Win32(0)
    } else if cfg!(target_os = "macos") {
        ParentWindow::AppKit(0)
    } else {
        ParentWindow::X11(0)
    };
    let result = EmbeddedWebView::create(
        CreateConfig {
            parent,
            kind: ViewKind::WebPreview,
            storage_directory: PathBuf::from("."),
            data_store_identifier: [0u8; 16],
            initial_url: "http://localhost:3000/".into(),
            initial_mobile: None,
            restricted: false,
            initial_cookies: Vec::new(),
            allowed_path_prefix: None,
        },
        wake,
    );
    assert_eq!(result.err(), Some(WebViewError::InvalidWindowHandle));
}

#[cfg(target_os = "linux")]
#[test]
fn wayland_parent_fails_cleanly_as_unsupported_without_panicking() {
    let wake: Wake = Arc::new(|| {});
    let result = EmbeddedWebView::create(
        CreateConfig {
            parent: ParentWindow::Wayland,
            kind: ViewKind::WebPreview,
            storage_directory: PathBuf::from("."),
            data_store_identifier: [0u8; 16],
            initial_url: "http://localhost:3000/".into(),
            initial_mobile: None,
            restricted: false,
            initial_cookies: Vec::new(),
            allowed_path_prefix: None,
        },
        wake,
    );
    assert_eq!(result.err(), Some(WebViewError::UnsupportedPlatform));
}
