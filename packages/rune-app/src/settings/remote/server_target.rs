//! Server target picker, shared by Settings -> Remote Access and Settings -> Chat, and
//! server-scoped lifecycle wrappers.
use super::Remote;
use crate::{
    backend::Backend,
    settings::{
        Preferences, ServerOwner,
        opencode::remote::{ServerPicker, ServersSupport, State as RemotePicker, Target},
    },
};
#[cfg(any(test, target_arch = "wasm32", mobile))]
use rune::Waker;
#[cfg(any(test, not(any(target_arch = "wasm32", mobile))))]
use rune::{El, col};
#[cfg(any(test, not(any(target_arch = "wasm32", mobile))))]
use rune_theme_codenomad::{Space, layout::Layout};
#[cfg(any(test, not(any(target_arch = "wasm32", mobile))))]
use std::{cell::RefCell, rc::Rc};

impl Remote {
    pub fn dismiss_picker(&mut self) -> bool {
        let closed_telegram = self.telegram.dismiss_picker();
        let closed_discord = self.discord.dismiss_picker();
        let closed_slack = self.slack.dismiss_picker();
        self.server.dismiss_picker() || closed_telegram || closed_discord || closed_slack
    }

    pub(super) fn active_backend<'a>(&'a self, prefs: &'a Preferences) -> Option<&'a Backend> {
        let filter = |b: &&Backend| {
            prefs.can_retry() && !prefs.transport_lost() && ServerOwner::backend_verified(b)
        };
        if self.server.is_local() {
            prefs.backend.as_ref().filter(filter)
        } else {
            self.server.backend().filter(filter)
        }
    }

    /// The backend whose bridge cards stay on screen: also while it is only being rechecked,
    /// until a read fails. Nothing is asked of it before `active_backend` returns it again.
    pub(super) fn shown_backend<'a>(&'a self, prefs: &'a Preferences) -> Option<&'a Backend> {
        self.active_backend(prefs).or_else(|| {
            let backend = if self.server.is_local() {
                prefs.backend.as_ref()
            } else {
                self.server.backend()
            };
            backend.filter(|_| prefs.can_retry() && !prefs.config_unreadable())
        })
    }

    #[cfg(any(test, target_arch = "wasm32", mobile))]
    pub fn poll(&mut self, prefs: &Preferences, wake: &Waker) -> bool {
        self.poll_with_servers(prefs, ServersSupport::Unsupported, wake)
    }

    #[cfg(test)]
    pub fn view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut Self>,
        edit: fn(&mut S) -> &mut Self,
    ) -> El {
        self.view_with_servers(shared, ServersSupport::Unsupported, layers, access, edit)
    }

    #[cfg(any(test, not(any(target_arch = "wasm32", mobile))))]
    pub(in crate::settings) fn view_with_servers<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        servers_support: ServersSupport,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut Self>,
        edit: fn(&mut S) -> &mut Self,
    ) -> El {
        let prefs = shared.borrow();
        let selector = self
            .server
            .selector_view(&prefs, servers_support, shared, layers, edit);
        let body = if !self.server.is_local() && !self.server.ready() {
            self.server.status_card_view(&prefs, edit)
        } else {
            drop(prefs);
            self.view_gated(shared, true, layers, access, access, edit)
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
}

impl Remote {
    /// A request in flight keeps the chosen server.
    pub(in crate::settings) fn holds_server(&self) -> bool {
        self.flight.is_some()
            || self.direct.writing()
            || self.approval.deciding()
            || self.starting.is_some()
            || !self.detached_mutations.is_empty()
            || self.telegram.has_write_in_flight()
            || self.discord.has_write_in_flight()
            || self.slack.has_write_in_flight()
    }
}

impl ServerPicker for Remote {
    const KEY: &'static str = "remote-server";

    fn picker(&mut self) -> &mut RemotePicker {
        &mut self.server
    }

    fn choose(&mut self, prefs: &mut Preferences, target: Target) {
        if self.holds_server() {
            self.server.dismiss_picker();
            return;
        }
        if self.server.preselect(prefs, target) {
            self.close();
        }
    }

    fn retry(&mut self) {
        self.close();
        self.server.retry();
    }
}
