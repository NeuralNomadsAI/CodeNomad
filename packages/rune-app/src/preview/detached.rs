//! A session's Web preview in its own window owned by the main window. It stays bound to its
//! session (and remains that session's browser-automation target) while the main window shows
//! any conversation; closing the window closes the preview.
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

use super::{PlatformHost, PreviewHost, ViewKind};
use crate::{State, backend::Backend};
use rune::WindowHandle;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Transfer {
    Detach,
    Redock,
}

pub(crate) struct Detached {
    pub(super) session_id: String,
    pub(super) tab_key: String,
    workspace_id: Option<String>,
    window: WindowHandle,
    visible: bool,
    docked_bounds: Option<[f32; 4]>,
    pub(super) platform: PlatformHost,
    /// Until the destination and controller are ready the guest keeps its old parent.
    pending: Option<Transfer>,
    next_detach: Option<(String, String)>,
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

pub(crate) fn is_detached(s: &State, session_id: &str) -> bool {
    s.preview
        .detached
        .as_ref()
        .is_some_and(|d| d.session_id == session_id)
}

/// `tab_key` owns the floating preview of `session_id`.
pub(super) fn is_detached_from(s: &State, session_id: &str, tab_key: &str) -> bool {
    s.preview
        .detached
        .as_ref()
        .is_some_and(|d| d.session_id == session_id && d.tab_key == tab_key)
}

/// Raises the floating window showing `session_id`, if any.
pub(super) fn focus(s: &State, session_id: &str) -> bool {
    let Some(detached) = s
        .preview
        .detached
        .as_ref()
        .filter(|d| d.session_id == session_id)
    else {
        return false;
    };
    detached.window.open();
    detached.window.focus();
    true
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

/// True while the floating window shows `session_id`'s ready page to the person.
pub(super) fn showing(s: &State, session_id: &str) -> bool {
    s.preview.detached.as_ref().is_some_and(|d| {
        let document = d.platform.document();
        d.session_id == session_id
            && window_shown(s, d)
            && document.visible
            && document.ready
            && d.platform.active_key() == Some(&(ViewKind::WebPreview, session_id.to_owned()))
    })
}
