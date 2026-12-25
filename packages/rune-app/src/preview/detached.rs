//! A tab's Web preview page in its own window owned by the main window. It stays that tab's page
//! (and the browser-automation target of its conversation there) while the main window shows
//! anything else; closing the window closes the preview.
//!
//! One window serves the whole run (`keep_running`): docking the preview back hides it, so
//! `on_close` distinguishes a failed first open from the person closing it.
mod authority;
mod lifecycle;
#[cfg(test)]
mod tests;
mod view;

pub(crate) use authority::TabHoldState;
pub(super) use authority::{hold_target, sync_authority};
pub(super) use lifecycle::{closed, poll, sync, take};
pub(crate) use lifecycle::{detach_active, redock};
pub(super) use view::{navigate, view};

use super::{PlatformHost, PreviewHost, PreviewKey, ViewKind};
use crate::{State, backend::Backend};
use rune::WindowHandle;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Transfer {
    Detach,
    Redock,
}

pub(crate) struct Detached {
    pub(super) page: PreviewKey,
    workspace_id: Option<String>,
    window: WindowHandle,
    visible: bool,
    docked_bounds: Option<[f32; 4]>,
    pub(super) platform: PlatformHost,
    /// Until the destination and controller are ready the guest keeps its old parent.
    pending: Option<Transfer>,
    next_detach: Option<PreviewKey>,
    /// The tab's connection when detaching: navigation and proxying keep using it whatever tab
    /// the main window shows.
    connection: Option<Backend>,
    /// The local binding captured when detaching: the agent keeps this session's browser while
    /// the main window shows another conversation.
    backend: Option<Backend>,
    /// The tab last confirmed that binding's authority.
    hold_live: bool,
    title_locale: Option<&'static str>,
    pub(super) viewport_picker_open: bool,
}

impl Detached {
    pub(super) fn waiting_for_window(&self) -> bool {
        self.visible && !self.window.is_ready() && self.platform.unavailable_key().is_none()
    }
}

/// The floating window hosts a live native view that is currently shown on screen.
#[cfg(any(test, target_os = "linux", target_os = "macos"))]
pub(super) fn is_native_visible(s: &State) -> bool {
    s.preview.detached.as_ref().is_some_and(|d| {
        d.platform.is_native_active() && window_shown(s, d) && d.platform.document().visible
    })
}

pub(crate) fn is_detached(s: &State, page: &PreviewKey) -> bool {
    s.preview.detached.as_ref().is_some_and(|d| d.page == *page)
}

fn minimized(window: &WindowHandle) -> bool {
    window
        .placement()
        .is_some_and(|placement| placement.minimized)
}

/// The floating window itself is on screen. Windows hides an owned window while its owner is
/// minimized without reporting it minimized.
fn window_shown(s: &State, detached: &Detached) -> bool {
    let owner_hidden = cfg!(target_os = "windows") && super::window_minimized(s);
    detached.visible && detached.window.is_ready() && !minimized(&detached.window) && !owner_hidden
}

/// True while the floating window shows that page, ready, to the person.
pub(super) fn showing(s: &State, page: &PreviewKey) -> bool {
    s.preview.detached.as_ref().is_some_and(|d| {
        let document = d.platform.document();
        d.page == *page
            && window_shown(s, d)
            && document.visible
            && document.ready
            && d.platform.active_key() == Some(&(ViewKind::WebPreview, page.clone()))
    })
}
