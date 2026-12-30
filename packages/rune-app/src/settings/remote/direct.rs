mod addresses;
mod guard;
mod port;
mod sync;
mod view;

use super::{ErrorText, Preferences, Remote, pairing_view, qr};
use crate::backend::Backend;
use codenomad_client::{
    Receiver, Sender,
    settings::{
        remote::{
            self, AuthStatus, DirectAccessMeta, DirectSetting, ListeningMode, NetworkAddress,
            PasswordSaved, split_remote_addresses,
        },
        server_admin,
    },
};
use rune::TextEdit;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct DirectAccess {
    owner: Option<String>,
    meta: Option<DirectAccessMeta>,
    meta_verified: bool,
    meta_server: Option<String>,
    meta_drop_gen: Option<u64>,
    meta_stream_drop_epoch: Option<u64>,
    meta_auth_gen: u64,
    auth: Option<AuthStatus>,
    auth_error: Option<ErrorText>,
    auth_gen: u64,
    pending_refresh: bool,
    meta_flight: Option<(u64, FlightStamp, Sender<()>, Receiver<MetaReply>)>,
    mode_flight: Option<(FlightStamp, Receiver<ModeReply>)>,
    password_flight: Option<(FlightStamp, Receiver<PasswordReply>)>,
    restart_flight: Option<Receiver<server_admin::Result<()>>>,
    #[cfg(any(mobile, test))]
    unconfirmed: bool,
    /// As in `Remote`: writes on servers this card has left.
    #[cfg(any(mobile, test))]
    left_unconfirmed: std::collections::BTreeSet<Option<String>>,
    meta_error: Option<ErrorText>,
    disclosure_override: Option<bool>,
    locked_info_open: bool,
    confirmed_mode: Option<(FlightStamp, ListeningMode)>,
    confirm_mode: Option<ListeningMode>,
    mode_error: Option<ErrorText>,
    port: TextEdit,
    password_form_open: bool,
    password: TextEdit,
    confirm: TextEdit,
    password_error: Option<ErrorText>,
    show_other_addresses: bool,
    address_qrs: HashMap<String, qr::QrMatrix>,
    address_copy: pairing_view::Copy,
    open_failed: bool,
    open_seq: u64,
}

type FlightStamp = (String, Option<String>, u64, u64, u64);
type ModeReply = remote::Result<(DirectSetting, Option<String>)>;

enum PasswordReply {
    Verified(PasswordSaved),
    ReauthRequired,
    Failed(remote::Error),
}

struct MetaReply {
    meta: Result<DirectAccessMeta, remote::Error>,
    auth: Result<AuthStatus, remote::Error>,
    verified: bool,
}

impl DirectAccess {
    fn current_stamp(prefs: &Preferences, backend: &Backend) -> FlightStamp {
        (
            backend.client_id.clone(),
            backend.client.server_identity().map(str::to_owned),
            backend.client.drop_generation(),
            backend.client.stream_drop_epoch(),
            prefs
                .authority_handle()
                .load(std::sync::atomic::Ordering::SeqCst),
        )
    }

    fn stamp_matches(prefs: &Preferences, backend: &Backend, stamp: &FlightStamp) -> bool {
        !prefs.transport_lost()
            && super::super::ServerOwner::backend_verified(backend)
            && stamp.0 == backend.client_id
            && stamp.1.as_deref() == backend.client.server_identity()
            && stamp.2 == backend.client.drop_generation()
            && stamp.3 == backend.client.stream_drop_epoch()
            && stamp.4
                == prefs
                    .authority_handle()
                    .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(super) fn writing(&self) -> bool {
        self.mode_flight.is_some() || self.password_flight.is_some()
    }

    #[cfg(any(mobile, test))]
    pub(super) fn has_unresolved_write(&self) -> bool {
        self.writing() || self.unconfirmed || !self.left_unconfirmed.is_empty()
    }

    pub fn close(&mut self) {
        #[cfg(any(mobile, test))]
        if self.unconfirmed || self.writing() {
            self.left_unconfirmed.insert(self.meta_server.clone());
        }
        let open_seq = self.open_seq.wrapping_add(1);
        self.wipe_password_fields();
        *self = Self {
            open_seq,
            confirmed_mode: self.confirmed_mode.take(),
            #[cfg(any(mobile, test))]
            left_unconfirmed: std::mem::take(&mut self.left_unconfirmed),
            ..Self::default()
        };
    }

    pub fn on_unverified(&mut self) {
        self.meta_flight = None;
        self.meta_verified = false;
        self.meta_drop_gen = None;
        self.meta_stream_drop_epoch = None;
        self.confirm_mode = None;
        self.auth = None;
    }

    fn form_matches_backend(&self, prefs: &Preferences, backend: &Backend) -> bool {
        self.meta_verified
            && !prefs.transport_lost()
            && super::super::ServerOwner::backend_verified(backend)
            && self.owner.as_deref() == Some(backend.client_id.as_str())
            && self.meta_drop_gen == Some(backend.client.drop_generation())
            && self.meta_stream_drop_epoch == Some(backend.client.stream_drop_epoch())
            && self.meta_server.as_deref() == backend.client.server_identity()
            && self.meta_auth_gen
                == prefs
                    .authority_handle()
                    .load(std::sync::atomic::Ordering::SeqCst)
    }

    fn wipe_password_fields(&mut self) {
        self.password = TextEdit::new("");
        self.confirm = TextEdit::new("");
    }

    fn mutating(&self, prefs: &Preferences) -> bool {
        self.mode_flight.is_some()
            || self.password_flight.is_some()
            || self.restart_flight.is_some()
            || prefs.direct_access_locked(self.owner.as_deref())
    }

    fn current_mode(&self) -> ListeningMode {
        self.meta
            .as_ref()
            .map(|m| m.listening_mode)
            .unwrap_or(ListeningMode::Local)
    }

    fn allow_external(&self) -> bool {
        self.current_mode() == ListeningMode::All
    }

    fn displayed_mode(&self) -> Option<ListeningMode> {
        let meta = self.meta.as_ref()?;
        if meta.listening_locked {
            return Some(meta.listening_mode);
        }
        self.confirmed_mode.as_ref().map(|(_, mode)| *mode)
    }

    fn restart_needed(&self) -> bool {
        // A saved port that is not the running one: a busy default stays silent; going back to
        // 9898 shows no notice until a saved port exists again.
        let port = self.meta.as_ref().is_some_and(|meta| {
            meta.saved_https_port
                .is_some_and(|port| meta.https_port != Some(port))
        });
        self.meta_verified
            && (port
                || self
                    .displayed_mode()
                    .is_some_and(|mode| mode != self.current_mode()))
    }

    fn remote_addresses(&self) -> (Option<&NetworkAddress>, Vec<&NetworkAddress>) {
        self.meta
            .as_ref()
            .filter(|_| self.meta_verified && self.allow_external())
            .map(|meta| split_remote_addresses(&meta.addresses))
            .unwrap_or_default()
    }

    pub(super) fn recommended_origin(&self) -> Option<&str> {
        self.remote_addresses()
            .0
            .map(|address| address.remote_url.as_str())
    }

    #[cfg(test)]
    pub(super) fn meta_loaded(&self) -> bool {
        self.meta_flight.is_none() && self.meta.is_some()
    }

    #[cfg(test)]
    pub(super) fn mode_idle(&self) -> bool {
        self.mode_flight.is_none()
    }

    #[cfg(test)]
    pub(super) fn restart_notice_shown(&self) -> bool {
        self.mode_flight.is_none() && self.restart_needed()
    }

    #[cfg(test)]
    pub(super) fn set_password_drafts(&mut self, password: &str, confirm: &str) {
        self.password = TextEdit::new(password);
        self.confirm = TextEdit::new(confirm);
    }

    #[cfg(test)]
    pub(super) fn password_idle(&self) -> bool {
        self.password_flight.is_none() && self.password_error.is_some()
    }

    #[cfg(test)]
    pub(super) fn password_saved(&self) -> bool {
        self.password_flight.is_none() && !self.password_form_open
    }

    #[cfg(test)]
    pub(super) fn password_drafts_empty(&self) -> bool {
        self.password.text.is_empty() && self.confirm.text.is_empty()
    }
}
