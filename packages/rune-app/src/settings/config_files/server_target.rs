//! Server target picker and server-scoped lifecycle wrappers for Settings -> Config Files.
use super::Editor;
use crate::{
    backend::Backend,
    settings::{
        Preferences,
        opencode::remote::{ServerPicker, ServersSupport, State as RemotePicker, Target},
    },
};
#[cfg(any(test, target_arch = "wasm32", mobile))]
use rune::Waker;
#[cfg(any(test, not(any(target_arch = "wasm32", mobile))))]
use rune::{El, col};
#[cfg(any(test, not(any(target_arch = "wasm32", mobile))))]
use rune_theme_codenomad::{Space, layout::Layout};
use std::sync::atomic::Ordering;

impl Editor {
    #[cfg(any(test, not(any(target_arch = "wasm32", mobile))))]
    pub fn dismiss_picker(&mut self) -> bool {
        self.server.dismiss_picker()
    }

    pub(super) fn active_backend<'a>(&'a self, prefs: &'a Preferences) -> Option<&'a Backend> {
        if self.server.is_local() {
            prefs.backend.as_ref()
        } else {
            self.server.backend()
        }
    }

    #[cfg(any(test, target_arch = "wasm32", mobile))]
    pub fn poll(&mut self, prefs: &Preferences, wake: &Waker, visible: bool) -> bool {
        self.poll_with_servers(prefs, ServersSupport::Unsupported, wake, visible)
    }

    #[cfg(any(test, not(any(target_arch = "wasm32", mobile))))]
    pub(in crate::settings) fn view_with_servers<S: 'static>(
        &self,
        servers_support: ServersSupport,
        layers: &mut Vec<El>,
        shared: &std::rc::Rc<std::cell::RefCell<Preferences>>,
        edit: fn(&mut S) -> &mut Editor,
    ) -> El {
        let prefs = shared.borrow();
        let selector = self
            .server
            .selector_view(&prefs, servers_support, shared, layers, edit);
        let body = if !self.server.is_local() && !self.server.ready() {
            self.server.status_card_view(&prefs, edit)
        } else {
            drop(prefs);
            self.view(layers, shared, edit)
        };
        if let Some(selector) = selector {
            col()
                .full_width()
                .separate(Space::Md)
                .child(selector)
                .child(body)
        } else {
            body
        }
    }
    pub(super) fn sync_server_owner(&mut self, backend: &Backend) -> bool {
        let Some(owner) = self.owner.as_mut() else {
            return false;
        };
        if owner.same_backend_server(backend) {
            if !owner.adopt_same_server(backend) {
                return false;
            }
            // Re-authenticated to the same server: preserve loaded files and unsaved edits,
            // cancelling reads and invalidating the baseline stamp so clean files reload
            // and dirty drafts run a non-destructive baseline check before any PUT.
            self.authority.fetch_add(1, Ordering::SeqCst);
            self.read = None;
            self.verified_stamp = None;
            self.last_stamp = None;
            self.saved_notice = false;
            if let Some(index) = self.active {
                self.conflict = false;
                self.notice = None;
                if self.preserve_draft_on_reconnect() {
                    self.goal = None;
                    self.reverify = true;
                } else {
                    self.reverify = false;
                    self.goal = Some(index);
                }
            }
            true
        } else {
            self.authority.fetch_add(1, Ordering::SeqCst);
            let authority = self.authority.clone();
            let server = std::mem::take(&mut self.server);
            *self = Self {
                authority,
                server,
                owner: Some(crate::settings::ServerOwner::from_backend(backend)),
                ..Self::default()
            };
            true
        }
    }
}

impl ServerPicker for Editor {
    const KEY: &'static str = "config-files-server";

    fn picker(&mut self) -> &mut RemotePicker {
        &mut self.server
    }

    fn choose(&mut self, prefs: &mut Preferences, target: Target) {
        if self.dirty() || self.busy() || !self.unconfirmed_writes.is_empty() {
            self.server.dismiss_picker();
            return;
        }
        if self.server.preselect(prefs, target) {
            self.authority.fetch_add(1, Ordering::SeqCst);
            let authority = self.authority.clone();
            let server = std::mem::take(&mut self.server);
            *self = Self {
                authority,
                server,
                ..Self::default()
            };
        }
    }

    fn retry(&mut self) {
        self.notice = None;
        self.server.retry();
    }
}
