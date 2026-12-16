//! Compatibility re-export of `codenomad-desktop-webview` (Windows WebView2, macOS WKWebView,
//! Linux WebKitGTK).
pub use codenomad_desktop_webview::*;

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::PathBuf, sync::Arc};

    #[test]
    fn reexport_exposes_shared_storage_and_fails_closed_on_zero_hwnd() {
        let wake: Wake = Arc::new(|| {});
        let result = EmbeddedWebView::create(
            CreateConfig {
                parent: ParentWindow::Win32(0),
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
}
