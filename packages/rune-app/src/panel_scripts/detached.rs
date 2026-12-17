//! Floating secondary native windows for detached right-panel extensions.
//! Any PsychoScript right-panel extension can detach from the narrow right-panel column into its
//! own resizable OS window (e.g. on a second monitor) and reattach back to the right panel in one
//! click while sharing the active session, locale, appearance, and composer/navigation actions.

mod floating;
mod lifecycle;
#[cfg(test)]
mod tests;

use std::{
    rc::Rc,
    sync::{Arc, Mutex},
};

use super::runtime::LinkTarget;

pub(super) use lifecycle::poll_detached;
pub(crate) use lifecycle::{detach_active, focus_if_detached};

#[derive(Default)]
struct Bridge {
    session: Option<String>,
    locale: &'static str,
    dark: bool,
    prefs_revision: u64,
    reattach: bool,
    closed: bool,
    badge: Option<String>,
    prefills: Vec<String>,
    shows: Vec<String>,
    links: Vec<(LinkTarget, codenomad_panel_script::Completer)>,
    worktrees_changed: bool,
    notes_changed: bool,
    plugin_global_changed: bool,
    plugin_session_changed: bool,
    window_wake: Option<codenomad_client::Wake>,
}

fn lock_bridge(bridge: &Mutex<Bridge>) -> std::sync::MutexGuard<'_, Bridge> {
    bridge
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(super) struct DetachedWindow {
    digest: String,
    window: Option<rune::WindowHandle>,
    lifetime: Rc<()>,
    #[cfg(test)]
    test_lifetime: Option<Rc<()>>,
    bridge: Arc<Mutex<Bridge>>,
}

impl DetachedWindow {
    pub(super) fn worktrees_changed(&self) {
        let mut bridge = lock_bridge(&self.bridge);
        bridge.worktrees_changed = true;
        if let Some(wake) = &bridge.window_wake {
            wake();
        }
    }

    pub(super) fn is_alive(&self) -> bool {
        Rc::strong_count(&self.lifetime) > 1
    }

    /// Its panel reads its notes again on the window's next poll.
    pub(super) fn notes_changed(&self) {
        let mut bridge = lock_bridge(&self.bridge);
        bridge.notes_changed = true;
        if let Some(wake) = &bridge.window_wake {
            wake();
        }
    }

    pub(super) fn plugin_data_changed(&self, is_global: bool) {
        let mut bridge = lock_bridge(&self.bridge);
        if is_global {
            bridge.plugin_global_changed = true;
        } else {
            bridge.plugin_session_changed = true;
        }
        if let Some(wake) = &bridge.window_wake {
            wake();
        }
    }

    pub(super) fn focus(&self) {
        if let Some(window) = &self.window {
            window.focus();
        }
    }

    pub(super) fn close(&mut self) {
        let mut bridge = lock_bridge(&self.bridge);
        bridge.closed = true;
        for (_, done) in bridge.links.drain(..) {
            done.complete("unavailable");
        }
        drop(bridge);
        #[cfg(test)]
        {
            self.test_lifetime = None;
        }
        if let Some(window) = self.window.take() {
            window.close();
        }
    }
}

impl Drop for DetachedWindow {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
pub(super) fn request_reattach_for_test(entry: &DetachedWindow) {
    lock_bridge(&entry.bridge).reattach = true;
}

#[cfg(test)]
pub(super) fn simulate_os_close_for_test(entry: &mut DetachedWindow) {
    entry.test_lifetime = None;
}
