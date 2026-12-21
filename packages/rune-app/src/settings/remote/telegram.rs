//! State model for the host-only native Telegram bridge card inside Settings -> Remote Access.
mod chats_view;
mod sync;
mod view;

use super::{Preferences, Remote, pairing_view};
use crate::backend::Backend;
use codenomad_client::{
    Receiver, Sender,
    telegram::{self, PairingChallenge, TelegramStatus, UpdateConfigRequest},
};
use rune::TextEdit;

pub(super) type FlightStamp = (String, Option<String>, u64, u64, u64);

#[derive(Clone, Debug)]
pub(super) enum Action {
    Refresh,
    UpdateConfig(UpdateConfigRequest),
    DeleteConfig,
    CreatePairing,
    CancelPairing,
    UnpairChat(i64),
}

pub(super) enum Reply {
    Status(Result<TelegramStatus, telegram::Error>),
    Updated(Result<TelegramStatus, telegram::Error>, bool),
    Deleted(Result<(), telegram::Error>),
    Paired(Result<PairingChallenge, telegram::Error>),
    PairingCancelled(Result<(), telegram::Error>),
    Unpaired(Result<TelegramStatus, telegram::Error>),
    Stale,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Confirm {
    DeleteConfig,
    UnpairChat(i64),
}

#[derive(Default)]
pub(super) struct TelegramBridge {
    owner: Option<String>,
    owner_server: Option<String>,
    owner_drop_gen: Option<u64>,
    owner_stream_drop_epoch: Option<u64>,
    owner_auth_gen: u64,
    status: Option<TelegramStatus>,
    status_verified: bool,
    hidden_unavailable: bool,
    needs_read: bool,
    pending_refresh: bool,
    read_flight: Option<(FlightStamp, Sender<()>, Receiver<Reply>)>,
    write_flight: Option<(FlightStamp, Receiver<Reply>)>,
    detached_writes: Vec<Receiver<Reply>>,
    #[cfg(mobile)]
    unconfirmed: bool,
    error: Option<&'static str>,
    read_error: Option<&'static str>,
    disclosure_override: Option<bool>,
    info_open: bool,
    token_form_open: bool,
    token: TextEdit,
    token_error: Option<&'static str>,
    default_chat_open: bool,
    pairing_code: Option<(String, u64)>,
    copy: pairing_view::Copy,
    confirm: Option<Confirm>,
}

impl TelegramBridge {
    pub(super) fn current_stamp(prefs: &Preferences, backend: &Backend) -> FlightStamp {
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

    pub(super) fn stamp_matches(
        prefs: &Preferences,
        backend: &Backend,
        stamp: &FlightStamp,
    ) -> bool {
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

    pub(super) fn matches_backend(&self, prefs: &Preferences, backend: &Backend) -> bool {
        !prefs.transport_lost()
            && super::super::ServerOwner::backend_verified(backend)
            && self.owner.as_deref() == Some(backend.client_id.as_str())
            && self.owner_server.as_deref() == backend.client.server_identity()
            && self.owner_drop_gen == Some(backend.client.drop_generation())
            && self.owner_stream_drop_epoch == Some(backend.client.stream_drop_epoch())
            && self.owner_auth_gen
                == prefs
                    .authority_handle()
                    .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(super) fn wipe_token_field(&mut self) {
        self.token = TextEdit::default();
        self.token_error = None;
    }

    pub(super) fn is_configured_or_enabled(&self) -> bool {
        self.status
            .as_ref()
            .is_some_and(|s| s.configured || s.enabled)
    }

    #[cfg(mobile)]
    pub(super) fn has_unresolved_write(&self) -> bool {
        self.write_flight.is_some() || !self.detached_writes.is_empty() || self.unconfirmed
    }

    pub fn close(&mut self) {
        let mut detached_writes = std::mem::take(&mut self.detached_writes);
        if let Some((_, rx)) = self.write_flight.take() {
            detached_writes.push(rx);
        }
        #[cfg(mobile)]
        let unconfirmed = self.unconfirmed || !detached_writes.is_empty();
        self.wipe_token_field();
        *self = Self {
            detached_writes,
            #[cfg(mobile)]
            unconfirmed,
            ..Self::default()
        };
    }

    pub fn on_unverified(&mut self) {
        self.read_flight = None;
        self.status_verified = false;
        self.hidden_unavailable = false;
        self.needs_read = true;
        self.default_chat_open = false;
        self.confirm = None;
    }

    pub(super) fn busy(&self) -> bool {
        self.read_flight.is_some() || self.has_write_in_flight()
    }

    pub(super) fn has_write_in_flight(&self) -> bool {
        self.write_flight.is_some() || !self.detached_writes.is_empty()
    }

    pub(super) fn dismiss_picker(&mut self) -> bool {
        std::mem::take(&mut self.default_chat_open)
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
    pub(super) fn token_text(&self) -> String {
        self.token.text.clone()
    }

    #[cfg(test)]
    pub(super) fn set_token_for_test(&mut self, text: &str) {
        self.token = TextEdit::new(text);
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

pub(super) fn error_key_for_config(err: telegram::Error, had_token: bool) -> &'static str {
    match err {
        telegram::Error::Invalid if had_token => "remoteControl.telegram.error.invalidToken",
        telegram::Error::Invalid => "remoteControl.telegram.error.invalidRequest",
        telegram::Error::BadGateway => "remoteControl.telegram.error.verifyFailed",
        telegram::Error::Unauthorized | telegram::Error::Forbidden => {
            "remoteControl.telegram.error.hostOnly"
        }
        telegram::Error::NotFound | telegram::Error::Unavailable => {
            "remoteControl.telegram.error.saveFailed"
        }
    }
}

pub(super) fn error_key_for_action(err: telegram::Error) -> &'static str {
    match err {
        telegram::Error::Invalid => "remoteControl.telegram.error.invalidRequest",
        telegram::Error::BadGateway => "remoteControl.telegram.error.verifyFailed",
        telegram::Error::Unauthorized | telegram::Error::Forbidden => {
            "remoteControl.telegram.error.hostOnly"
        }
        telegram::Error::NotFound | telegram::Error::Unavailable => {
            "remoteControl.telegram.error.actionFailed"
        }
    }
}
