//! What the three bridge cards' views do alike. Their layouts stay with each service.
use super::{Bridge, Confirm, Service};
use crate::{
    backend::Backend,
    settings::{
        Preferences,
        remote::{Remote, bridge_common::build_unbound_thread_options},
    },
};
use codenomad_client::direct::DirectThreadSummary;
use rune::Waker;
use rune_theme_codenomad::select::SelectOption;
use std::{cell::RefCell, rc::Rc};

/// Acts on the window's connected server, if there is one.
pub(in crate::settings::remote) fn with_backend(
    remote: &mut Remote,
    shared: &RefCell<Preferences>,
    act: impl FnOnce(&mut Remote, &Preferences, &Backend, &Waker),
) {
    let prefs = shared.borrow();
    if let Some(backend) = remote.active_backend(&prefs).cloned()
        && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
    {
        act(remote, &prefs, &backend, wake);
    }
}

/// A click handler around [`with_backend`].
pub(in crate::settings::remote) fn on_backend<S: 'static, A>(
    shared: &Rc<RefCell<Preferences>>,
    access: fn(&mut S) -> Option<&mut Remote>,
    act: A,
) -> impl Fn(&mut S) + use<S, A>
where
    A: Fn(&mut Remote, &Preferences, &Backend, &Waker) + 'static,
{
    let shared = shared.clone();
    move |s: &mut S| {
        if let Some(remote) = access(s) {
            with_backend(remote, &shared, &act);
        }
    }
}

impl<S: Service> Bridge<S> {
    /// Whether the card's controls accept input.
    pub(in crate::settings::remote) fn ready(&self, available: bool) -> bool {
        available && !self.busy() && self.status_verified && !self.needs_read
    }

    pub(in crate::settings::remote) fn is_open(&self) -> bool {
        self.disclosure_override
            .unwrap_or_else(|| self.is_configured_or_enabled())
    }

    pub(in crate::settings::remote) fn toggle_disclosure(&mut self) {
        let open = !self.is_open();
        self.disclosure_override = Some(open);
        if !open {
            self.info_open = false;
            self.token_form_open = false;
            self.wipe_tokens();
            self.confirm = None;
            self.default_picker_open = false;
            self.thread_picker_open = false;
            self.advanced_open = false;
        }
    }

    pub(in crate::settings::remote) fn toggle_advanced(&mut self) {
        self.advanced_open = !self.advanced_open;
        if !self.advanced_open {
            self.default_picker_open = false;
            self.token_form_open = false;
            self.wipe_tokens();
            self.confirm = None;
        }
    }

    pub(in crate::settings::remote) fn toggle_token_form(&mut self) {
        self.token_form_open = !self.token_form_open;
        self.confirm = None;
        if !self.token_form_open {
            self.wipe_tokens();
        }
    }

    /// Opens an inline confirmation, closing the token form.
    pub(in crate::settings::remote) fn ask(&mut self, confirm: Confirm<S::PairId>) {
        self.token_form_open = false;
        self.wipe_tokens();
        self.confirm = Some(confirm);
    }

    /// The Direct threads left to link: the chosen one's position and id, and the picker options.
    pub(in crate::settings::remote) fn unbound_threads(
        &self,
        status: &S::Status,
    ) -> Option<(usize, String, Vec<SelectOption>)> {
        let unbound: Vec<&DirectThreadSummary> = self
            .direct_threads
            .iter()
            .filter(|th| !S::is_bound(status, &th.id))
            .collect();
        let current = self
            .selected_thread_id
            .as_deref()
            .and_then(|sel| unbound.iter().position(|th| th.id == sel))
            .unwrap_or(0);
        let selected = unbound.get(current)?.id.clone();
        Some((current, selected, build_unbound_thread_options(&unbound)))
    }
}
