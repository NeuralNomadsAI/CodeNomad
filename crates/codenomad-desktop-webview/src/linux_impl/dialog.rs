//! WebKitGTK suspends JavaScript while a question inside the view waits for an answer.
use super::{PlatformWebView, X11Host};
use crate::Bounds;
use gtk::{cairo, prelude::*};

pub(super) struct Clip {
    dialog: gtk::glib::WeakRef<gtk::Widget>,
    pane: Bounds,
    placement: [i32; 3],
    message: Option<(gtk::glib::WeakRef<gtk::ScrolledWindow>, i32, i32)>,
}

impl Drop for Clip {
    fn drop(&mut self) {
        if let Some((weak, w, h)) = &self.message
            && let Some(message) = weak.upgrade()
        {
            message.set_size_request(*w, *h);
        }
    }
}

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
        let Some((area, dialog)) = pane.zip(self.script_dialog()) else {
            // Unmap before parking so a focused prompt cannot keep keyboard input.
            if host.dialog_clip.borrow().is_some() {
                self.end_hidden_input();
            }
            return;
        };
        let window = &host.gtk_window;
        let scale = window.scale_factor();
        let w = (area.width as i32 / scale).max(1);
        let h = (area.height as i32 / scale).max(1);
        // WebKit can pause on mousedown. Resizing the page here could send
        // mouseup to another control. Center and clip the existing surface.
        let x = (window.allocated_width() - w) / 2;
        let y = (window.allocated_height() - h) / 2;
        let placement = [x, y, scale];
        if host.dialog_clip.borrow().as_ref().is_some_and(|clip| {
            clip.pane == area
                && clip.placement == placement
                && clip.dialog.upgrade().as_ref() == Some(&dialog)
        }) {
            return;
        }
        // Restore WebKit's original request before fitting a different pane.
        // Only shrink the message, leaving the title and controls accessible.
        host.dialog_clip.take();
        let (_, size) = dialog.preferred_size();
        let mut message = None;
        if (size.width > w || size.height > h)
            && let Some(scroll) = message_area(&dialog)
        {
            let (mw, mh) = scroll.size_request();
            let fit = |requested: i32, excess: i32| {
                if requested > 0 && excess > 0 {
                    (requested - excess).max(1)
                } else {
                    requested
                }
            };
            scroll.set_size_request(fit(mw, size.width - w), fit(mh, size.height - h));
            message = Some((scroll.downgrade(), mw, mh));
        }
        host.dialog_clip.replace(Some(Clip {
            dialog: dialog.downgrade(),
            pane: area,
            placement,
            message,
        }));
        let clip = cairo::Region::create_rectangle(&cairo::RectangleInt::new(x, y, w, h));
        window.shape_combine_region(Some(&clip));
        host.move_to(area.x - x * scale, area.y - y * scale);
    }
}
