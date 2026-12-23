//! State model for the native Discord bridge card inside Settings -> Remote Access.
mod channels_view;
mod sync;
mod threads_view;
mod view;

use super::{
    Preferences, Remote,
    bridge_common::{FlightStamp, current_stamp, stamp_matches},
    pairing_view,
};
use crate::backend::Backend;
use codenomad_client::{
    Receiver, Sender,
    direct::DirectThreadSummary,
    discord::{
        self, DiscordStatus, PairingChallenge, SetBindingRequest, TestMessageRequest,
        TestMessageResponse, ThreadBinding, UpdateConfigRequest,
    },
};
use rune::TextEdit;

#[derive(Clone, Debug)]
pub(super) enum Action {
    Refresh,
    UpdateConfig(UpdateConfigRequest),
    DeleteConfig,
    CreatePairing,
    CancelPairing,
    UnpairChannel(String),
    SetBinding {
        thread_id: String,
        request: SetBindingRequest,
    },
    RemoveBinding(String),
    SendTest(TestMessageRequest),
}

pub(super) enum Reply {
    Status(
        Result<DiscordStatus, discord::Error>,
        Option<Vec<DirectThreadSummary>>,
    ),
    Updated(Result<DiscordStatus, discord::Error>, bool),
    Deleted(Result<(), discord::Error>),
    Paired(Result<PairingChallenge, discord::Error>),
    PairingCancelled(Result<(), discord::Error>),
    Unpaired(Result<DiscordStatus, discord::Error>),
    BindingUpdated(Result<DiscordStatus, discord::Error>),
    TestSent(Result<TestMessageResponse, discord::Error>, Option<String>),
    Stale,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Confirm {
    DeleteConfig,
    UnpairChannel(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TestedDestination {
    pub bot_id: Option<String>,
    pub thread_id: Option<String>,
    pub channel_id: String,
}

impl TestedDestination {
    pub(super) fn matches_binding(&self, binding: &ThreadBinding) -> bool {
        self.thread_id.as_deref() == Some(binding.thread_id.as_str())
            && self.channel_id == binding.channel_id
    }

    pub(super) fn matches_default_channel(&self, status: &DiscordStatus) -> bool {
        self.thread_id.is_none()
            && status.bindings.is_empty()
            && status.auto_mirror_new_threads
            && status.default_channel_id.as_deref() == Some(self.channel_id.as_str())
    }

    pub(super) fn matches_status(&self, status: &DiscordStatus) -> bool {
        status.configured
            && status.enabled
            && self.bot_id == status.bot_id
            && match &self.thread_id {
                Some(_) => status.bindings.iter().any(|b| self.matches_binding(b)),
                None => self.matches_default_channel(status),
            }
    }
}

#[derive(Default)]
pub(super) struct DiscordBridge {
    owner: Option<String>,
    owner_server: Option<String>,
    owner_drop_gen: Option<u64>,
    owner_stream_drop_epoch: Option<u64>,
    owner_auth_gen: u64,
    status: Option<DiscordStatus>,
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
    default_channel_open: bool,
    thread_picker_open: bool,
    selected_thread_id: Option<String>,
    test_sent_for: Option<TestedDestination>,
    pairing_code: Option<(String, u64)>,
    copy: pairing_view::Copy,
    confirm: Option<Confirm>,
}

pub(super) fn is_bridge_ready(status: &DiscordStatus) -> bool {
    status.configured
        && status.enabled
        && status.running
        && status.last_error.is_none()
        && !status.paired_channels.is_empty()
        && (!status.bindings.is_empty()
            || (status.auto_mirror_new_threads && status.default_channel_id.is_some()))
}

pub(super) fn bridge_state(status: &DiscordStatus) -> (&'static str, &'static str, bool) {
    if !status.configured {
        (
            "stopped",
            "remoteControl.discord.state.notConfigured",
            false,
        )
    } else if !status.enabled {
        ("stopped", "remoteControl.discord.state.paused", true)
    } else if status.last_error.is_some() {
        ("error", "remoteControl.discord.state.error", true)
    } else if is_bridge_ready(status) {
        ("connected", "remoteControl.discord.state.ready", false)
    } else if status.running {
        ("connected", "remoteControl.discord.state.connected", false)
    } else {
        (
            "connecting",
            "remoteControl.discord.state.connecting",
            false,
        )
    }
}

impl DiscordBridge {
    pub(super) fn current_stamp(prefs: &Preferences, backend: &Backend) -> FlightStamp {
        current_stamp(prefs, backend)
    }

    pub(super) fn stamp_matches(
        prefs: &Preferences,
        backend: &Backend,
        stamp: &FlightStamp,
    ) -> bool {
        stamp_matches(prefs, backend, stamp)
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
        self.default_channel_open = false;
        self.thread_picker_open = false;
        self.confirm = None;
    }

    pub(super) fn busy(&self) -> bool {
        self.read_flight.is_some() || self.has_write_in_flight()
    }

    pub(super) fn has_write_in_flight(&self) -> bool {
        self.write_flight.is_some() || !self.detached_writes.is_empty()
    }

    pub(super) fn dismiss_picker(&mut self) -> bool {
        std::mem::take(&mut self.default_channel_open)
            | std::mem::take(&mut self.thread_picker_open)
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

pub(super) fn error_key_for_config(err: discord::Error, had_token: bool) -> &'static str {
    match err {
        discord::Error::Invalid if had_token => "remoteControl.discord.error.invalidToken",
        discord::Error::Invalid => "remoteControl.discord.error.invalidRequest",
        discord::Error::BadGateway => "remoteControl.discord.error.verifyFailed",
        discord::Error::Unauthorized
        | discord::Error::Forbidden
        | discord::Error::NotFound
        | discord::Error::Unavailable => "remoteControl.discord.error.saveFailed",
    }
}

pub(super) fn error_key_for_action(err: discord::Error) -> &'static str {
    match err {
        discord::Error::Invalid => "remoteControl.discord.error.invalidRequest",
        discord::Error::BadGateway => "remoteControl.discord.error.verifyFailed",
        discord::Error::Unauthorized
        | discord::Error::Forbidden
        | discord::Error::NotFound
        | discord::Error::Unavailable => "remoteControl.discord.error.actionFailed",
    }
}
