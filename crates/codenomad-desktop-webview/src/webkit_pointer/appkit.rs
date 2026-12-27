use super::{Action, WebViewError};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{CGDisplayBounds, CGEvent, CGMainDisplayID, CGScrollEventUnit};
use objc2_foundation::NSProcessInfo;
pub(super) use objc2_web_kit::WKWebView as View;

pub(super) fn send(view: &View, x: f64, y: f64, action: Action) -> Result<(), WebViewError> {
    let window_number = view.window().map_or(0, |window| window.windowNumber());
    // SAFETY: the preview owns a live, main-thread WKWebView.
    let zoom = unsafe { view.pageZoom() };
    let point = view.convertPoint_toView(CGPoint::new(x * zoom, y * zoom), None);
    let kind = match action {
        Action::Wheel(dx, dy) => {
            let wheel = CGEvent::new_scroll_wheel_event2(
                None,
                CGScrollEventUnit::Pixel,
                2,
                (-dy * zoom).round() as i32,
                (-dx * zoom).round() as i32,
                0,
            )
            .ok_or(WebViewError::RuntimeInitFailed)?;
            // A CG-backed NSEvent has no window. WebKit reads locationInWindow directly,
            // so convert the Y axis only and leave the window's screen origin out.
            let height = CGDisplayBounds(CGMainDisplayID()).size.height;
            CGEvent::set_location(Some(&wheel), CGPoint::new(point.x, height - point.y));
            let event = NSEvent::eventWithCGEvent(&wheel).ok_or(WebViewError::RuntimeInitFailed)?;
            view.scrollWheel(&event);
            return Ok(());
        }
        Action::Down => NSEventType::LeftMouseDown,
        Action::Up => NSEventType::LeftMouseUp,
        // WKWebView routes mouseMoved through a tracking area on the front window.
        // The drag responder also delivers motion with no buttons down to a hidden view.
        Action::Move | Action::Drag => NSEventType::LeftMouseDragged,
    };
    let pressed = matches!(action, Action::Down | Action::Drag);
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        kind, point, NSEventModifierFlags::empty(), NSProcessInfo::processInfo().systemUptime(),
        window_number, None, 0, isize::from(!matches!(action, Action::Move)), if pressed { 1.0 } else { 0.0 },
    ).ok_or(WebViewError::RuntimeInitFailed)?;
    match action {
        Action::Down => view.mouseDown(&event),
        Action::Up => view.mouseUp(&event),
        _ => view.mouseDragged(&event),
    }
    Ok(())
}
