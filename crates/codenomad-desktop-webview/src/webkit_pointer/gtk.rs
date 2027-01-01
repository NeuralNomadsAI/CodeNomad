use super::{Action, WebViewError};
use gtk::{
    gdk, glib,
    glib::translate::{ToGlibPtr, from_glib_full},
    prelude::*,
};
pub(super) use webkit2gtk::WebView as View;
use webkit2gtk::WebViewExt;

// WebKitGTK converts smooth mouse-wheel ticks to pixels using Scrollbar::pixelsPerLineStep.
fn ticks(pixels: f64, extent: i32) -> f64 {
    pixels / f64::from(extent.max(1)).powf(2.0 / 3.0).floor()
}

pub(super) fn send(view: &View, x: f64, y: f64, action: Action) -> Result<(), WebViewError> {
    let window = view.window().ok_or(WebViewError::RuntimeInitFailed)?;
    let device = view
        .display()
        .default_seat()
        .and_then(|seat| seat.pointer())
        .ok_or(WebViewError::RuntimeInitFailed)?;
    let zoom = view.zoom_level();
    let (x, y) = (x * zoom, y * zoom);
    let (_, left, top) = window.origin();
    let (root_x, root_y) = (x + f64::from(left), y + f64::from(top));
    let time = (glib::monotonic_time() / 1000) as u32;
    let kind = match action {
        Action::Move | Action::Drag => gdk::ffi::GDK_MOTION_NOTIFY,
        Action::Down => gdk::ffi::GDK_BUTTON_PRESS,
        Action::Up => gdk::ffi::GDK_BUTTON_RELEASE,
        Action::Wheel(..) => gdk::ffi::GDK_SCROLL,
    };
    // SAFETY: gdk_event_new transfers ownership. gdk 0.18's Event::new copies the allocation.
    let mut event: gdk::Event = unsafe { from_glib_full(gdk::ffi::gdk_event_new(kind)) };
    event.as_mut().window = window.to_glib_full();
    event.set_device(Some(&device));
    event.set_source_device(Some(&device));
    let signal = match action {
        Action::Move | Action::Drag => {
            let e = event
                .downcast_mut::<gdk::EventMotion>()
                .ok_or(WebViewError::InvalidBounds)?
                .as_mut();
            (e.x, e.y, e.x_root, e.y_root, e.time) = (x, y, root_x, root_y, time);
            if matches!(action, Action::Drag) {
                e.state = gdk::ffi::GDK_BUTTON1_MASK;
            }
            "motion-notify-event"
        }
        Action::Down | Action::Up => {
            let e = event
                .downcast_mut::<gdk::EventButton>()
                .ok_or(WebViewError::InvalidBounds)?
                .as_mut();
            (e.x, e.y, e.x_root, e.y_root, e.time) = (x, y, root_x, root_y, time);
            e.button = 1;
            if matches!(action, Action::Up) {
                e.state = gdk::ffi::GDK_BUTTON1_MASK;
                "button-release-event"
            } else {
                "button-press-event"
            }
        }
        Action::Wheel(dx, dy) => {
            let e = event
                .downcast_mut::<gdk::EventScroll>()
                .ok_or(WebViewError::InvalidBounds)?
                .as_mut();
            (e.x, e.y, e.x_root, e.y_root, e.time) = (x, y, root_x, root_y, time);
            e.direction = gdk::ffi::GDK_SCROLL_SMOOTH;
            e.delta_x = ticks(dx * zoom, view.allocated_width());
            e.delta_y = ticks(dy * zoom, view.allocated_height());
            "scroll-event"
        }
    };
    // GTK's global event queue routes input by the mapped window under the real pointer.
    view.emit_by_name::<bool>(signal, &[&event]);
    Ok(())
}
