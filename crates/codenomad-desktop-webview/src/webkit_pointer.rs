//! Deliver the page engine's pointer steps to the owned view, including behind another tab.
use crate::{PageOp, WebViewError};

#[cfg(target_os = "macos")]
#[path = "webkit_pointer/appkit.rs"]
mod platform;
#[cfg(target_os = "macos")]
pub(crate) use platform::keep_keyboard;
#[cfg(target_os = "linux")]
#[path = "webkit_pointer/gtk.rs"]
mod platform;

#[derive(Clone, Copy)]
enum Action {
    Move,
    Drag,
    Down,
    Up,
    Wheel(f64, f64),
}

pub(crate) fn dispatch(view: &platform::View, op: PageOp) -> Result<PageOp, WebViewError> {
    let (x, y, action) = match &op {
        PageOp::Pointer(e) => {
            let action = match (e.kind, e.button) {
                ("mouseMoved", None) => Action::Move,
                ("mouseMoved", Some("left")) => Action::Drag,
                ("mousePressed", Some("left")) => Action::Down,
                ("mouseReleased", Some("left")) => Action::Up,
                _ => return Err(WebViewError::UnsupportedPlatform),
            };
            (e.x, e.y, action)
        }
        PageOp::Wheel(e) => (e.x, e.y, Action::Wheel(e.delta_x, e.delta_y)),
        _ => return Ok(op),
    };
    op.validate()?;
    platform::send(view, x, y, action)?;
    // Let WebKit process the event and return the live document token before the next step.
    Ok(PageOp::Checkpoint)
}

/// The steps after which a page's file chooser is the agent's, not the person's.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn activates(op: &PageOp) -> bool {
    matches!(op, PageOp::Pointer(e) if e.kind == "mousePressed" && e.button == Some("left"))
        || matches!(
            op,
            PageOp::Call {
                function: "programmatic-click",
                ..
            }
        )
}
