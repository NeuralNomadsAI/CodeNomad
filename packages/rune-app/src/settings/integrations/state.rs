use super::{Install, ScopeChoices};
use crate::{
    backend::Backend,
    platform,
    settings::{ExternalLink, stats::dates::Visibility},
};
use codenomad_client::settings::integrations::{
    BindingState, HostOffer, HostState, IntegrationFamily, IntegrationScope, IntegrationView,
    IntegrationsSnapshot, RuntimeState,
};
use std::collections::BTreeMap;

mod conversation;
mod mutations;
mod poll;
mod reads;
#[cfg(test)]
mod tests;

pub(crate) use conversation::Conversation;

pub(super) const EVENT_COALESCE_SECS: f64 = 0.3;

pub(super) enum LoadState {
    Idle,
    Loading,
    Ready(IntegrationsSnapshot),
    Unsupported,
    Error,
}

impl Default for LoadState {
    fn default() -> Self {
        Self::Idle
    }
}

pub(super) struct Notice {
    pub text: String,
    pub error: bool,
}

pub(super) struct PendingConfirm {
    pub(super) install: Install,
    authority: u64,
    epoch: u64,
    directory: String,
}

pub(super) struct OfferChooser {
    pub id: String,
    pub offers: Vec<HostOffer>,
    authority: u64,
    epoch: u64,
    session_epoch: u64,
    directory: String,
    session_id: String,
}

type TransportKey = (String, u64, bool, Option<(bool, Option<u64>)>);

#[derive(Default)]
pub(in crate::settings) struct Panel {
    scope: Option<(String, String, Option<String>)>,
    transport: Option<TransportKey>,
    backend: Option<Backend>,
    workspace: Option<String>,
    session: Option<String>,
    directory: Option<String>,
    authority: u64,
    online: bool,
    last_hint: u64,
    last_session_hint: u64,
    epoch: u64,
    session_epoch: u64,
    due: Option<f64>,
    dirty_while_reading: bool,
    visible: bool,
    visibility: Visibility,
    wake: Option<rune::Waker>,
    reads: platform::reads::Reads,
    pub(super) load: LoadState,
    pub(super) stale: bool,
    pub(super) refresh_error: bool,
    read_flight: Option<reads::ReadFlight>,
    pub(super) bindings: BTreeMap<String, BindingState>,
    pub(super) offers: BTreeMap<String, Vec<HostOffer>>,
    // Missing attachment routes affect their own operation, not the catalogue or its installer.
    attach_unsupported: bool,
    detach_unsupported: bool,
    detail_flights: Vec<reads::DetailFlight>,
    attach_probe: Option<mutations::AttachProbe>,
    pub(super) chooser: Option<OfferChooser>,
    pub(super) confirm: Option<PendingConfirm>,
    mutation: Option<mutations::MutationFlight>,
    pub(super) notice: Option<Notice>,
    pub(super) scopes: ScopeChoices,
    pub(super) open_picker: Option<String>,
    pub(super) open_info: Option<String>,
    pub(super) docs_link: ExternalLink,
}

impl Panel {
    pub(super) fn available(&self) -> bool {
        self.scope.is_some() && self.online
    }

    pub(super) fn fresh(&self) -> bool {
        self.available()
            && !self.stale
            && self.read_flight.is_none()
            && self.due.is_none()
            && matches!(self.load, LoadState::Ready(_))
    }

    pub(super) fn reading(&self) -> bool {
        self.read_flight.is_some()
    }

    pub(super) fn busy(&self) -> bool {
        self.mutation.is_some() || self.attach_probe.is_some()
    }

    pub(super) fn has_session(&self) -> bool {
        self.session.is_some()
    }

    pub(super) fn selected_scope(&self, entry: &IntegrationView) -> IntegrationScope {
        self.scopes.get(entry, true)
    }

    pub(super) fn set_scope(&mut self, id: &str, scope: IntegrationScope) {
        if let Some(entry) = self.entry(id)
            && entry.family == IntegrationFamily::Native
        {
            return;
        }
        self.scopes.set(id, scope);
    }

    pub(super) fn toggle_info(&mut self, id: &str) {
        if self.open_info.as_deref() == Some(id) {
            self.open_info = None;
        } else {
            self.open_info = Some(id.to_owned());
        }
    }

    pub(in crate::settings) fn dismiss_overlay(&mut self) -> bool {
        if self.confirm.take().is_some() {
            return true;
        }
        if self.chooser.take().is_some() {
            return true;
        }
        if let Some(probe) = self.attach_probe.take() {
            probe.cancel.close();
            return true;
        }
        self.open_info.take().is_some()
    }

    pub(in crate::settings) fn suspend(&mut self) {
        self.cancel_reads();
        self.revoke_intents();
        let in_flight = self.mutation.take();
        *self = Self {
            mutation: in_flight,
            ..Self::default()
        };
    }

    pub(super) fn refresh(&mut self) {
        if !self.available() {
            return;
        }
        self.revoke_intents();
        self.notice = None;
        self.docs_link.clear();
        self.refresh_error = false;
        self.directory = None;
        self.bindings.clear();
        self.offers.clear();
        if matches!(self.load, LoadState::Ready(_)) {
            self.stale = true;
        }
        self.epoch = self.epoch.wrapping_add(1);
        self.cancel_reads();
        self.dirty_while_reading = false;
        self.due = Some(0.0);
        if let Some(wake) = &self.wake {
            wake();
        }
    }

    fn entry(&self, id: &str) -> Option<&IntegrationView> {
        let LoadState::Ready(snapshot) = &self.load else {
            return None;
        };
        snapshot.integrations.iter().find(|item| item.id == id)
    }

    fn revoke_intents(&mut self) {
        self.confirm = None;
        self.chooser = None;
        if let Some(probe) = self.attach_probe.take() {
            probe.cancel.close();
        }
    }

    fn mark_unsupported(&mut self) {
        self.cancel_reads();
        self.revoke_intents();
        self.bindings.clear();
        self.offers.clear();
        self.stale = false;
        self.refresh_error = false;
        self.dirty_while_reading = false;
        self.due = None;
        self.load = LoadState::Unsupported;
    }
}

fn native_binding(entry: &IntegrationView) -> bool {
    entry.family == IntegrationFamily::Native && entry.state == RuntimeState::Ok && !entry.ambiguous
}

fn native_attachable(entry: &IntegrationView) -> bool {
    native_binding(entry)
        && entry
            .status
            .as_ref()
            .and_then(|s| s.host.as_ref())
            .is_none_or(|h| h.state == HostState::Ok)
}
