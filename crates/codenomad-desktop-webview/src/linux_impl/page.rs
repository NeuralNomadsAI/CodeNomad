//! Linux `WebKitGTK` page automation operations, snapshots, scripts, title, and diagnostics.
use super::PlatformWebView;
use crate::{PageOp, ViewKind, WebViewError};
use gtk::{cairo, gdk, gio, glib};
use javascriptcore::ValueExt;
use webkit2gtk::{
    BackForwardListExt, BackForwardListItemExt, SnapshotOptions, SnapshotRegion, WebViewExt,
};

fn screenshot(surface: cairo::Surface) -> Option<String> {
    let image = cairo::ImageSurface::try_from(surface).ok()?;
    // The returned image dimensions already count physical pixels.
    image.set_device_scale(1.0, 1.0);
    let pixels = gdk::pixbuf_get_from_surface(&image, 0, 0, image.width(), image.height())?;
    let png = pixels.save_to_bufferv("png", &[]).ok()?;
    let data = glib::base64_encode(&png);
    Some(format!(r#"{{"data":"{data}"}}"#))
}

impl PlatformWebView {
    pub(crate) fn page_op(
        &self,
        op: crate::PageOp,
        expected_document: Option<&str>,
        callback: crate::SnapshotCallback,
    ) -> Result<(), WebViewError> {
        let state = self
            .inner
            .try_borrow()
            .map_err(|_| WebViewError::RuntimeInitFailed)?;
        if state.disposed || state.kind != ViewKind::WebPreview {
            return Err(WebViewError::RuntimeInitFailed);
        }
        drop(state);
        let view = self
            .webview
            .as_ref()
            .ok_or(WebViewError::RuntimeInitFailed)?;
        if matches!(
            op,
            PageOp::Viewport
                | PageOp::Geometry { .. }
                | PageOp::ScrollIntoView { .. }
                | PageOp::Pointer(_)
                | PageOp::Wheel(_)
                | PageOp::Screenshot
        ) {
            self.prepare_hidden_input();
        }
        if matches!(op, PageOp::Screenshot) {
            view.snapshot(
                SnapshotRegion::Visible,
                SnapshotOptions::NONE,
                None::<&gio::Cancellable>,
                move |result| {
                    let data = result.ok().and_then(screenshot);
                    callback(data.ok_or(WebViewError::RuntimeInitFailed));
                },
            );
            return Ok(());
        }
        let click = matches!(&op, PageOp::Pointer(e) if matches!(e.kind, "mousePressed" | "mouseReleased"))
            || matches!(
                op,
                PageOp::Call {
                    function: "programmatic-click",
                    ..
                }
            );
        let op = crate::webkit_pointer::dispatch(view, op)?;
        let (script, callback) = if let crate::PageOp::History { capture } = op {
            let list = view
                .back_forward_list()
                .ok_or(WebViewError::NavigationFailed)?;
            let items = [-1, 0, 1].map(|offset| list.nth_item(offset));
            let snapshot =
                self.history
                    .borrow_mut()
                    .snapshot(capture, items, PartialEq::eq, |item| {
                        item.uri().map(|uri| uri.to_string())
                    });
            crate::webkit_history::with_witness(snapshot, callback)
        } else {
            (
                crate::page::webkit_script(&op, expected_document)?,
                callback,
            )
        };
        // The chooser request arrives asynchronously from the web process. Keep the
        // interception local to this event, independent of how the page lease ends.
        let callback = if click {
            super::signals::guard_chooser(view, callback)
        } else {
            callback
        };
        view.run_javascript_in_world(
            &script,
            "codenomad-browser",
            None::<&gio::Cancellable>,
            move |value| {
                let text = value
                    .ok()
                    .and_then(|value| value.js_value())
                    .map(|value| value.to_str().to_string());
                callback(text.ok_or(WebViewError::RuntimeInitFailed));
            },
        );
        Ok(())
    }

    pub(crate) fn read_diagnostics(&self, _after: u64) -> Result<String, WebViewError> {
        Err(WebViewError::UnsupportedPlatform)
    }

    pub(crate) fn restart_diagnostics(&self) {}

    pub(crate) fn title(&self) -> Option<String> {
        self.webview.as_ref()?.title().map(|s| s.to_string())
    }

    pub(crate) fn snapshot(&self, callback: crate::SnapshotCallback) -> Result<(), WebViewError> {
        let state = self
            .inner
            .try_borrow()
            .map_err(|_| WebViewError::RuntimeInitFailed)?;
        if state.disposed || state.kind != ViewKind::WebPreview {
            return Err(WebViewError::RuntimeInitFailed);
        }
        drop(state);
        let view = self
            .webview
            .as_ref()
            .ok_or(WebViewError::RuntimeInitFailed)?;
        view.run_javascript_in_world(
            crate::SNAPSHOT_PROGRAM,
            "codenomad-browser",
            None::<&gio::Cancellable>,
            move |value| {
                let text = value
                    .ok()
                    .and_then(|value| value.js_value())
                    .map(|value| value.to_str().to_string());
                callback(text.ok_or(WebViewError::RuntimeInitFailed));
            },
        );
        Ok(())
    }

    pub(crate) fn preview_script(&self, script: &str, done: impl FnOnce(String) + 'static) -> bool {
        let Some(view) = &self.webview else {
            return false;
        };
        view.run_javascript_in_world(
            script,
            "codenomad-preview-comment",
            None::<&webkit2gtk::gio::Cancellable>,
            move |result| {
                done(
                    result
                        .ok()
                        .and_then(|value| value.js_value())
                        .map(|value| value.to_string())
                        .unwrap_or_default(),
                )
            },
        );
        true
    }
}
