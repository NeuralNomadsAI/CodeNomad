//! WebKitGTK suspends JavaScript while a question inside the view waits for an answer.
use super::{PlatformWebView, X11Host};
use crate::Bounds;
use gtk::{cairo, prelude::*};

impl X11Host {
    pub(super) fn move_to(&self, x: i32, y: i32) {
        // SAFETY: this display owns the realized child. X11 uses physical pixels.
        unsafe {
            (self.xlib.XMoveWindow)(self.x11_display.cast(), self.child_window, x, y);
            (self.xlib.XFlush)(self.x11_display.cast());
        }
    }
}

fn message_area(widget: &gtk::Widget) -> Option<gtk::ScrolledWindow> {
    if let Some(area) = widget.downcast_ref::<gtk::ScrolledWindow>() {
        return Some(area.clone());
    }
    widget
        .downcast_ref::<gtk::Container>()?
        .children()
        .iter()
        .find_map(message_area)
}

impl PlatformWebView {
    fn script_dialog(&self) -> Option<gtk::Widget> {
        // GTK 3 embeds the dialog inside the view, even when unmapped. Use
        // the live child until WebKitGTK exposes a dialog-closed signal.
        let mut dialog = None;
        self.webview.as_ref()?.forall(|child| {
            if child.type_().name() == "WebKitScriptDialogImpl" {
                dialog = Some(child.clone());
            }
        });
        dialog
    }

    pub(crate) fn has_script_dialog(&self) -> bool {
        self.script_dialog().is_some()
    }

    pub(crate) fn place_script_dialog(&self, pane: Option<Bounds>) {
        let Some(host) = &self.x11 else { return };
        if !host.hidden_input.get() {
            return;
        }
        let Some((area, dialog)) = pane.and_then(|p| Some((p, self.script_dialog()?))) else {
            // Unmap before parking so a focused prompt cannot keep keyboard input.
            if host.dialog_clip.get().is_some() {
                self.end_hidden_input();
            }
            return;
        };
        let window = &host.gtk_window;
        let scale = window.scale_factor();
        let w = area.width as i32 / scale;
        let h = area.height as i32 / scale;
        // WebKit sizes the scrollable message from the original viewport.
        // Leave the title, answer field and buttons within the visible pane.
        let (_, size) = dialog.preferred_size();
        if (size.width > w || size.height > h)
            && let Some(message) = message_area(&dialog)
        {
            let (mw, mh) = message.size_request();
            message.set_size_request(
                (mw - (size.width - w).max(0)).max(1),
                (mh - (size.height - h).max(0)).max(1),
            );
        }
        // WebKit can pause on mousedown. Resizing the page here could send
        // mouseup to another control. Center and clip the existing surface.
        let x = (window.allocated_width() - w) / 2;
        let y = (window.allocated_height() - h) / 2;
        let key = Some((area, [x, y, scale]));
        if host.dialog_clip.replace(key) != key {
            let clip = cairo::Region::create_rectangle(&cairo::RectangleInt::new(x, y, w, h));
            window.shape_combine_region(Some(&clip));
            host.move_to(area.x - x * scale, area.y - y * scale);
        }
    }
}
