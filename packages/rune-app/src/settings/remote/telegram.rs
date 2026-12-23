//! State model for the native Telegram bridge card inside Settings -> Remote Access.
mod chats_view;
mod sync;
mod threads_view;
mod view;

use super::{Preferences, Remote, pairing_view, qr};
use crate::backend::Backend;
use codenomad_client::{
    Receiver, Sender,
    direct::DirectThreadSummary,
    telegram::{
        self, PairingChallenge, SetBindingRequest, TelegramStatus, TestMessageRequest,
        TestMessageResponse, UpdateConfigRequest,
    },
};
use rune::TextEdit;
use std::cell::RefCell;

pub(super) type FlightStamp = (String, Option<String>, u64, u64, u64);

#[derive(Clone, Debug)]
pub(super) enum Action {
    Refresh,
    UpdateConfig(UpdateConfigRequest),
    DeleteConfig,
    CreatePairing,
    CancelPairing,
    UnpairChat(i64),
    SetBinding {
        thread_id: String,
        request: SetBindingRequest,
    },
    RemoveBinding(String),
    SendTest(TestMessageRequest),
}

pub(super) enum Reply {
    Status(
        Result<TelegramStatus, telegram::Error>,
        Option<Vec<DirectThreadSummary>>,
    ),
    Updated(Result<TelegramStatus, telegram::Error>, bool),
    Deleted(Result<(), telegram::Error>),
    Paired(Result<PairingChallenge, telegram::Error>),
    PairingCancelled(Result<(), telegram::Error>),
    Unpaired(Result<TelegramStatus, telegram::Error>),
    BindingUpdated(Result<TelegramStatus, telegram::Error>),
    TestSent(Result<TestMessageResponse, telegram::Error>, Option<String>),
    Stale,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Confirm {
    DeleteConfig,
    UnpairChat(i64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TestedDestination {
    pub bot_id: Option<i64>,
    pub thread_id: Option<String>,
    pub chat_id: i64,
    pub message_thread_id: Option<i64>,
}

impl TestedDestination {
    pub(super) fn matches_binding(
        &self,
        binding: &codenomad_client::telegram::ThreadBinding,
    ) -> bool {
        self.thread_id.as_deref() == Some(binding.thread_id.as_str())
            && self.chat_id == binding.chat_id
            && self.message_thread_id == binding.message_thread_id
    }

    pub(super) fn matches_default_chat(&self, status: &TelegramStatus) -> bool {
        self.thread_id.is_none()
            && self.message_thread_id.is_none()
            && status.bindings.is_empty()
            && status.auto_mirror_new_threads
            && status.default_chat_id == Some(self.chat_id)
    }

    pub(super) fn matches_status(&self, status: &TelegramStatus) -> bool {
        status.configured
            && status.enabled
            && self.bot_id == status.bot_id
            && match &self.thread_id {
                Some(_) => status.bindings.iter().any(|b| self.matches_binding(b)),
                None => self.matches_default_chat(status),
            }
    }
}

pub(super) struct TelegramBridge {
    owner: Option<String>,
    owner_server: Option<String>,
    owner_drop_gen: Option<u64>,
    owner_stream_drop_epoch: Option<u64>,
    owner_auth_gen: u64,
    status: Option<TelegramStatus>,
    direct_threads: Vec<DirectThreadSummary>,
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
    advanced_open: bool,
    info_open: bool,
    token_form_open: bool,
    token: TextEdit,
    token_error: Option<&'static str>,
    default_chat_open: bool,
    thread_picker_open: bool,
    selected_thread_id: Option<String>,
    create_topic: bool,
    test_sent_for: Option<TestedDestination>,
    pairing_code: Option<(String, u64)>,
    pairing_qr: RefCell<Option<(String, Option<qr::QrMatrix>)>>,
    copy: pairing_view::Copy,
    confirm: Option<Confirm>,
}

impl Default for TelegramBridge {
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
            #[cfg(mobile)]
            unconfirmed: false,
            error: None,
            read_error: None,
            disclosure_override: None,
            advanced_open: false,
            info_open: false,
            token_form_open: false,
            token: TextEdit::default(),
            token_error: None,
            default_chat_open: false,
            thread_picker_open: false,
            selected_thread_id: None,
            create_topic: true,
            test_sent_for: None,
            pairing_code: None,
            pairing_qr: RefCell::new(None),
            copy: pairing_view::Copy::default(),
            confirm: None,
        }
    }
}

pub(super) fn valid_bot_username(username: &str) -> bool {
    (3..=64).contains(&username.len())
        && username
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub(super) fn is_bridge_ready(status: &TelegramStatus) -> bool {
    status.configured
        && status.enabled
        && status.running
        && status.last_error.is_none()
        && !status.paired_chats.is_empty()
        && (!status.bindings.is_empty()
            || (status.auto_mirror_new_threads && status.default_chat_id.is_some()))
}

pub(super) fn bridge_state(status: &TelegramStatus) -> (&'static str, &'static str, bool) {
    if !status.configured {
        (
            "stopped",
            "remoteControl.telegram.state.notConfigured",
            false,
        )
    } else if !status.enabled {
        ("stopped", "remoteControl.telegram.state.paused", true)
    } else if status.last_error.is_some() {
        ("error", "remoteControl.telegram.state.error", true)
    } else if is_bridge_ready(status) {
        ("connected", "remoteControl.telegram.state.ready", false)
    } else if status.running {
        ("connected", "remoteControl.telegram.state.connected", false)
    } else {
        (
            "connecting",
            "remoteControl.telegram.state.connecting",
            false,
        )
    }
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
        self.thread_picker_open = false;
        self.confirm = None;
        self.pairing_qr.get_mut().take();
    }

    pub(super) fn cached_pairing_qr<R>(
        &self,
        link: &str,
        render: impl FnOnce(&qr::QrMatrix) -> R,
    ) -> Option<R> {
        let mut cache = self.pairing_qr.borrow_mut();
        let hit = cache
            .as_ref()
            .is_some_and(|(cached_link, _)| cached_link == link);
        if !hit {
            *cache = Some((link.to_owned(), qr::encode(link)));
        }
        cache
            .as_ref()
            .and_then(|(_, matrix)| matrix.as_ref())
            .map(render)
    }

    pub(super) fn clear_pairing_qr(&self) {
        self.pairing_qr.borrow_mut().take();
    }

    pub(super) fn busy(&self) -> bool {
        self.read_flight.is_some() || self.has_write_in_flight()
    }

    pub(super) fn has_write_in_flight(&self) -> bool {
        self.write_flight.is_some() || !self.detached_writes.is_empty()
    }

    pub(super) fn dismiss_picker(&mut self) -> bool {
        std::mem::take(&mut self.default_chat_open) | std::mem::take(&mut self.thread_picker_open)
    }

    #[cfg(test)]
    pub(super) fn test_sent_target(&self) -> Option<Option<&str>> {
        self.test_sent_for.as_ref().map(|t| t.thread_id.as_deref())
    }

    #[cfg(test)]
    pub(super) fn test_sent_destination(&self) -> Option<&TestedDestination> {
        self.test_sent_for.as_ref()
    }

    #[cfg(test)]
    pub(super) fn status_loaded(&self) -> bool {
        self.status_verified && self.status.is_some() && !self.busy()
    }

    pub(super) fn awaits_pairing(&self) -> bool {
        self.status_verified
            && self
                .status
                .as_ref()
                .is_some_and(|s| s.active_pairing.is_some())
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
        telegram::Error::Unauthorized
        | telegram::Error::Forbidden
        | telegram::Error::NotFound
        | telegram::Error::Unavailable => "remoteControl.telegram.error.saveFailed",
    }
}

pub(super) fn error_key_for_action(err: telegram::Error) -> &'static str {
    match err {
        telegram::Error::Invalid => "remoteControl.telegram.error.invalidRequest",
        telegram::Error::BadGateway => "remoteControl.telegram.error.verifyFailed",
        telegram::Error::Unauthorized
        | telegram::Error::Forbidden
        | telegram::Error::NotFound
        | telegram::Error::Unavailable => "remoteControl.telegram.error.actionFailed",
    }
}
