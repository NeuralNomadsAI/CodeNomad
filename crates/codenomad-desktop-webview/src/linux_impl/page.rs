//! Linux `WebKitGTK` page automation operations, snapshots, scripts, title, and diagnostics.
use super::{PlatformWebView, X11Host};
use crate::{Bounds, PageOp, ViewKind, WebViewError};
use gtk::{cairo, gdk, gio, glib, prelude::*};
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

impl X11Host {
    fn move_to(&self, x: i32, y: i32) {
        // SAFETY: this display owns the realized child. X11 uses physical pixels.
        unsafe {
            (self.xlib.XMoveWindow)(self.x11_display.cast(), self.child_window, x, y);
            (self.xlib.XFlush)(self.x11_display.cast());
        }
    }

    pub(super) fn park(&self) {
        self.move_to(-(Bounds::MAX_EXTENT as i32), 0);
    }
}

impl PlatformWebView {
    pub(crate) fn has_script_dialog(&self) -> bool {
        // GTK 3 embeds the dialog inside the view, even when unmapped. Use
        // the live child until WebKitGTK exposes a dialog-closed signal.
        let mut waiting = false;
        if let Some(view) = &self.webview {
            view.forall(|child| waiting |= child.type_().name() == "WebKitScriptDialogImpl");
        }
        waiting
    }

    pub(crate) fn place_script_dialog(&self, pane: Option<Bounds>) {
        let Some(host) = &self.x11 else { return };
        if !host.hidden_input.get() {
            return;
        }
        let area = pane.filter(|_| self.has_script_dialog());
        if host.dialog_clip.replace(area) == area {
            return;
        }
        let window = &host.gtk_window;
        let Some(area) = area else {
            host.park();
            window.shape_combine_region(None);
            return;
        };
        // WebKit can pause on mousedown. Resizing the page here could send
        // mouseup to another control. Center and clip the existing surface.
        let scale = window.scale_factor();
        let w = area.width as i32 / scale;
        let h = area.height as i32 / scale;
        let x = (window.allocated_width() - w) / 2;
        let y = (window.allocated_height() - h) / 2;
        let clip = cairo::Region::create_rectangle(&cairo::RectangleInt::new(x, y, w, h));
        window.shape_combine_region(Some(&clip));
        host.move_to(area.x - x * scale, area.y - y * scale);
    }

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
        let activation = state.agent_activation.clone();
        drop(state);
        let view = self
            .webview
            .as_ref()
            .ok_or(WebViewError::RuntimeInitFailed)?;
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
        let armed = if crate::webkit_pointer::activates(&op) {
            op.validate()?;
            !activation.replace(true)
        } else {
            false
        };
        let op = crate::webkit_pointer::dispatch(view, op).inspect_err(|_| {
            if armed {
                activation.set(false);
            }
        })?;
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
