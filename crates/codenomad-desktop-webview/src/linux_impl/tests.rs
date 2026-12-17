use super::PlatformWebView;
use crate::{CreateConfig, ParentWindow, ViewKind, WebViewError};
use std::{path::PathBuf, sync::Arc};

#[test]
fn wayland_parent_returns_unsupported_platform_cleanly() {
    let config = CreateConfig {
        parent: ParentWindow::Wayland,
        kind: ViewKind::WebPreview,
        storage_directory: PathBuf::from("/tmp/codenomad-wayland-test"),
        data_store_identifier: [0u8; 16],
        initial_url: "https://example.com".to_owned(),
        initial_mobile: None,
        restricted: false,
        initial_cookies: Vec::new(),
        allowed_path_prefix: None,
    };
    let err = match PlatformWebView::create(config, Arc::new(|| {})) {
        Ok(_) => panic!("expected UnsupportedPlatform on Wayland parent"),
        Err(err) => err,
    };
    assert_eq!(err, WebViewError::UnsupportedPlatform);
}
