//! State shared by the Telegram, Discord and Slack bridge cards, and what each service supplies.
mod sync;
mod view;

pub(super) use view::{on_backend, with_backend};

use super::{
    Preferences,
    bridge_common::{FlightStamp, can_read},
    pairing_view,
};
use crate::{backend::Backend, platform::TaskBound};
use codenomad_client::{Receiver, Sender, direct::DirectThreadSummary};
use std::sync::atomic::Ordering;

/// What one messaging service does its own way. Implementors hold the card's own fields.
pub(super) trait Service: Default + Sized + 'static {
    type Status: Send + Sync + 'static;
    type Config: Send + 'static;
    type Binding: Send + 'static;
    type Test: Send + 'static;
    type Receipt: Send + 'static;
    type Tested;
    /// Identifier of a paired chat or channel.
    type PairId: PartialEq + Send + 'static;

    const ERRORS: ErrorKeys;
    /// Discord and Slack ask for the server's identity once more after a refused write.
    const ATTESTS_REFUSED_WRITE: bool;

    fn status(backend: &Backend)
    -> impl Future<Output = Result<Self::Status, Failure>> + TaskBound;
    /// Sends one write request. `Action::Refresh` is a read and answers `Reply::Stale`.
    fn write(
        backend: &Backend,
        action: Action<Self>,
    ) -> impl Future<Output = Reply<Self>> + TaskBound;
    fn take_dirty(prefs: &Preferences) -> bool;

    fn configured(status: &Self::Status) -> bool;
    fn enabled(status: &Self::Status) -> bool;
    /// Expiry of the pairing challenge the server holds.
    fn pairing_expiry(status: &Self::Status) -> Option<u64>;
    fn end_pairing(status: &mut Self::Status);
    fn is_paired(status: &Self::Status, id: &Self::PairId) -> bool;
    fn is_bound(status: &Self::Status, thread_id: &str) -> bool;
    fn tested(
        status: Option<&Self::Status>,
        thread_id: Option<String>,
        receipt: Self::Receipt,
    ) -> Self::Tested;
    fn still_tested(tested: &Self::Tested, status: &Self::Status) -> bool;

    /// Clears the secrets typed into the card.
    fn wipe(&mut self);
    fn on_unverified(&mut self) {}
    /// Closes the token form once a new status settles it.
    fn settle_form(_bridge: &mut Bridge<Self>, _next: &Self::Status) {}
}

pub(super) struct ErrorKeys {
    pub invalid_token: &'static str,
    pub invalid_request: &'static str,
    pub verify_failed: &'static str,
    pub save_failed: &'static str,
    pub action_failed: &'static str,
}

/// The services' client errors, which share these variants.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Failure {
    Unauthorized,
    /// Forbidden or not found: the card hides.
    Refused,
    Invalid,
    BadGateway,
    Unavailable,
}

pub(super) enum Action<S: Service> {
    Refresh,
    UpdateConfig(S::Config),
    DeleteConfig,
    CreatePairing,
    CancelPairing,
    Unpair(S::PairId),
    SetBinding {
        thread_id: String,
        request: S::Binding,
    },
    RemoveBinding(String),
    SendTest(S::Test),
}

pub(super) struct Challenge<T> {
    pub code: String,
    pub expires_at: u64,
    pub status: T,
}

pub(super) enum Reply<S: Service> {
    Status(Result<S::Status, Failure>, Option<Vec<DirectThreadSummary>>),
    /// The flag tells whether the request carried a token.
    Updated(Result<S::Status, Failure>, bool),
    Deleted(Result<(), Failure>),
    Paired(Result<Challenge<S::Status>, Failure>),
    PairingCancelled(Result<(), Failure>),
    Unpaired(Result<S::Status, Failure>),
    BindingUpdated(Result<S::Status, Failure>),
    TestSent(Result<S::Receipt, Failure>, Option<String>),
    Stale,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Confirm<Id> {
    DeleteConfig,
    Unpair(Id),
}

pub(super) struct Bridge<S: Service> {
    owner: Option<String>,
    owner_server: Option<String>,
    owner_drop_gen: Option<u64>,
    owner_stream_drop_epoch: Option<u64>,
    owner_auth_gen: u64,
    pub(super) status: Option<S::Status>,
    pub(super) direct_threads: Vec<DirectThreadSummary>,
    pub(super) status_verified: bool,
    pub(super) hidden_unavailable: bool,
    pub(super) needs_read: bool,
    pending_refresh: bool,
    pub(super) read_flight: Option<(FlightStamp, Sender<()>, Receiver<Reply<S>>)>,
    pub(super) write_flight: Option<(FlightStamp, Receiver<Reply<S>>)>,
    detached_writes: Vec<Receiver<Reply<S>>>,
    #[cfg(any(mobile, test))]
    unconfirmed: bool,
    /// As in `Remote`: writes on servers this card has left.
    #[cfg(any(mobile, test))]
    left_unconfirmed: std::collections::BTreeSet<Option<String>>,
    pub(super) error: Option<&'static str>,
    pub(super) read_error: Option<&'static str>,
    pub(super) disclosure_override: Option<bool>,
    pub(super) advanced_open: bool,
    pub(super) info_open: bool,
    pub(super) token_form_open: bool,
    pub(super) token_error: Option<&'static str>,
    pub(super) default_picker_open: bool,
    pub(super) thread_picker_open: bool,
    pub(super) selected_thread_id: Option<String>,
    pub(super) test_sent_for: Option<S::Tested>,
    pub(super) pairing_code: Option<(String, u64)>,
    pub(super) copy: pairing_view::Copy,
    pub(super) confirm: Option<Confirm<S::PairId>>,
    pub(super) own: S,
}

// Not derived: the derive would also ask `Default` of the service's associated types.
impl<S: Service> Default for Bridge<S> {
    fn default() -> Self {
        Self {
            owner: None,
            owner_server: None,
            owner_drop_gen: None,
            owner_stream_drop_epoch: None,
            owner_auth_gen: 0,
            status: None,
            direct_threads: Vec::new(),
            status_verified: false,
            hidden_unavailable: false,
            needs_read: false,
            pending_refresh: false,
            read_flight: None,
            write_flight: None,
            detached_writes: Vec::new(),
            #[cfg(any(mobile, test))]
            unconfirmed: false,
            #[cfg(any(mobile, test))]
            left_unconfirmed: Default::default(),
            error: None,
            read_error: None,
            disclosure_override: None,
            advanced_open: false,
            info_open: false,
            token_form_open: false,
            token_error: None,
            default_picker_open: false,
            thread_picker_open: false,
            selected_thread_id: None,
            test_sent_for: None,
            pairing_code: None,
            copy: pairing_view::Copy::default(),
            confirm: None,
            own: S::default(),
        }
    }
}

impl<S: Service> Bridge<S> {
    pub(super) fn matches_backend(&self, prefs: &Preferences, backend: &Backend) -> bool {
        can_read(prefs, backend)
            && self.owner.as_deref() == Some(backend.client_id.as_str())
            && self.owner_server.as_deref() == backend.client.server_identity()
            && self.owner_drop_gen == Some(backend.client.drop_generation())
            && self.owner_stream_drop_epoch == Some(backend.client.stream_drop_epoch())
            && self.owner_auth_gen == prefs.authority_handle().load(Ordering::SeqCst)
    }

    pub(super) fn wipe_tokens(&mut self) {
        self.own.wipe();
        self.token_error = None;
    }

    /// For services that close their token form when the status settles.
    pub(super) fn settle_token_form(&mut self, configured: bool, healthy: bool) {
        let was_configured = self.status.as_ref().is_some_and(S::configured);
        if was_configured && !configured {
            self.advanced_open = false;
            self.token_form_open = false;
            self.confirm = None;
            self.wipe_tokens();
        } else if !self.advanced_open && configured && healthy {
            self.token_form_open = false;
            self.wipe_tokens();
        }
    }

    pub(super) fn is_configured_or_enabled(&self) -> bool {
        self.status
            .as_ref()
            .is_some_and(|s| S::configured(s) || S::enabled(s))
    }

    #[cfg(any(mobile, test))]
    pub(super) fn has_unresolved_write(&self) -> bool {
        self.has_write_in_flight() || self.unconfirmed || !self.left_unconfirmed.is_empty()
    }

    pub(super) fn close(&mut self) {
        #[cfg(any(mobile, test))]
        if self.unconfirmed || self.write_flight.is_some() {
            self.left_unconfirmed.insert(self.owner_server.clone());
        }
        let mut detached_writes = std::mem::take(&mut self.detached_writes);
        if let Some((_, rx)) = self.write_flight.take() {
            detached_writes.push(rx);
        }
        self.wipe_tokens();
        *self = Self {
            detached_writes,
            #[cfg(any(mobile, test))]
            left_unconfirmed: std::mem::take(&mut self.left_unconfirmed),
            ..Self::default()
        };
    }

    pub(super) fn on_unverified(&mut self) {
        self.read_flight = None;
        self.status_verified = false;
        self.hidden_unavailable = false;
        self.needs_read = true;
        self.default_picker_open = false;
        self.thread_picker_open = false;
        self.confirm = None;
        self.own.on_unverified();
    }

    pub(super) fn busy(&self) -> bool {
        self.read_flight.is_some() || self.has_write_in_flight()
    }

    pub(super) fn has_write_in_flight(&self) -> bool {
        self.write_flight.is_some() || !self.detached_writes.is_empty()
    }

    /// Whether the card shows this server's status, recent enough to write over.
    pub(super) fn accepts_write(&self, prefs: &Preferences, backend: &Backend) -> bool {
        self.ready(true) && self.matches_backend(prefs, backend)
    }

    pub(super) fn dismiss_picker(&mut self) -> bool {
        std::mem::take(&mut self.default_picker_open) | std::mem::take(&mut self.thread_picker_open)
    }

    pub(super) fn awaits_pairing(&self) -> bool {
        self.status_verified
            && self
                .status
                .as_ref()
                .is_some_and(|s| S::pairing_expiry(s).is_some())
    }

    #[cfg(test)]
    pub(super) fn test_sent_destination(&self) -> Option<&S::Tested> {
        self.test_sent_for.as_ref()
    }

    #[cfg(test)]
    pub(super) fn status_loaded(&self) -> bool {
        self.status_verified && self.status.is_some() && !self.busy()
    }

    #[cfg(test)]
    pub(super) fn is_hidden(&self) -> bool {
        self.hidden_unavailable && !self.busy()
    }

    #[cfg(test)]
    pub(super) fn pairing_code_for_test(&self) -> Option<&str> {
        self.pairing_code.as_ref().map(|(c, _)| c.as_str())
    }

    #[cfg(test)]
    pub(super) fn visible_error(&self) -> Option<&'static str> {
        self.error.or(self.read_error)
    }
}
