use super::Preferences;
use crate::{backend::Backend, platform, strings::t};
use codenomad_client::{
    Receiver, Sender, bounded,
    settings::remote::{self, Device, Pairing, Status, TunnelState},
};
use rune::{Waker, edit::TextEdit};
use std::time::Duration;

pub(super) mod approval;
mod bridge_common;
mod device_actions;
mod direct;
mod discord;
mod pairing_view;
mod poll;
mod qr;
mod requests;
mod server_target;
mod slack;
mod telegram;
#[cfg(test)]
mod tests;
mod view;

const CONNECTING_POLL_DELAY: Duration = Duration::from_secs(3);

fn connecting_poll_delay(consecutive_errors: u32) -> Duration {
    CONNECTING_POLL_DELAY.saturating_mul(1u32 << consecutive_errors.min(4))
}

#[derive(Clone, Debug)]
pub(super) enum ErrorText {
    Key(&'static str),
    Raw(String),
}

impl ErrorText {
    pub fn from_remote(err: remote::Error, fallback_key: &'static str) -> Self {
        match err {
            remote::Error::Server(message) => Self::Raw(message),
            remote::Error::Transport
            | remote::Error::InvalidResponse
            | remote::Error::SaveFailed => Self::Key(fallback_key),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Key(key) => t(key),
            Self::Raw(message) => message,
        }
    }
}

#[derive(Default)]
pub(super) struct Remote {
    owner: Option<String>,
    owner_server: Option<String>,
    owner_drop_gen: Option<u64>,
    owner_stream_drop_epoch: Option<u64>,
    owner_auth_gen: u64,
    snapshot_verified: bool,
    devices_verified: bool,
    snapshot: Option<Snapshot>,
    pairing: Option<ActivePairing>,
    flight: Option<Flight>,
    starting: Option<Starting>,
    start_pairing: Option<remote::StartResponse>,
    detached_mutations: Vec<(String, Option<String>, Receiver<Reply>)>,
    pending_refresh: bool,
    recheck: Option<(Sender<()>, Receiver<()>)>,
    consecutive_poll_errors: u32,
    error: Option<ErrorText>,
    mutation_error: Option<(MutationOutcome, ErrorText)>,
    explicit_refresh: bool,
    needs_read: bool,
    unconfirmed: Option<Mutation>,
    #[cfg(mobile)]
    suspended_unconfirmed: bool,
    disabled_info_open: bool,
    previews_info_open: bool,
    approval_draft: approval::Draft,
    rename_draft: Option<(String, TextEdit)>,
    direct_origin: Option<String>,
    direct_origin_open: bool,
    copy: pairing_view::Copy,
    direct: direct::DirectAccess,
    telegram: telegram::TelegramBridge,
    discord: discord::DiscordBridge,
    slack: slack::SlackBridge,
    server: super::opencode::remote::State,
}

type FlightStamp = (String, Option<String>, u64, u64, u64);
type Flight = (FlightStamp, Option<Sender<()>>, Receiver<Reply>);

struct Starting {
    id: String,
    flight: Flight,
}

type Snapshot = (Status, Option<Vec<Device>>);

struct SnapshotRead {
    status: Status,
    devices: Option<Vec<Device>>,
    devices_error: Option<remote::Error>,
    verified: bool,
}

pub(super) struct ActivePairing {
    pub pairing: Pairing,
    pub direct: bool,
}

#[derive(Clone)]
enum Action {
    Refresh { explicit: bool },
    Start,
    Stop,
    CancelStart(String),
    SetPreviews(bool),
    PairTunnel,
    PairDirect,
    Revoke(String),
    Rename(String, String),
}

fn can_stop(status: &Status) -> bool {
    status.manageable
        && !status.disabled_by_administrator
        && (status.enabled || (status.starts_on_launch && status.state == TunnelState::Error))
}

#[derive(Clone)]
enum MutationOutcome {
    Start,
    Stop,
    SetPreviews(bool),
    Pair,
    Revoke(String),
    Rename(String, String),
}

impl MutationOutcome {
    fn confirmed(&self, status: &Status, devices: Option<&[Device]>, devices_error: bool) -> bool {
        match self {
            Self::Start => status.enabled,
            Self::Stop => !status.enabled && !status.starts_on_launch,
            Self::SetPreviews(desired) => status.previews == *desired,
            Self::Pair => false,
            Self::Revoke(id) => {
                !devices_error && devices.is_some_and(|list| !list.iter().any(|d| d.id == *id))
            }
            Self::Rename(id, expected) => {
                !devices_error
                    && devices
                        .is_some_and(|list| list.iter().any(|d| d.id == *id && d.name == *expected))
            }
        }
    }
}

enum Mutation {
    Start,
    Stop,
    SetPreviews(bool),
    Pair,
    Revoke(String, Option<ErrorText>),
    Rename(String, String, Option<ErrorText>),
}

impl Mutation {
    fn outcome(&self) -> MutationOutcome {
        match self {
            Self::Start => MutationOutcome::Start,
            Self::Stop => MutationOutcome::Stop,
            Self::SetPreviews(desired) => MutationOutcome::SetPreviews(*desired),
            Self::Pair => MutationOutcome::Pair,
            Self::Revoke(id, _) => MutationOutcome::Revoke(id.clone()),
            Self::Rename(id, expected, _) => MutationOutcome::Rename(id.clone(), expected.clone()),
        }
    }
}

enum Reply {
    Snapshot(Result<SnapshotRead, remote::Error>, Option<remote::Error>),
    Started(Result<remote::StartResponse, remote::Error>),
    Status(Result<Status, remote::Error>),
    Pairing(Result<(Pairing, bool), remote::Error>),
}

impl Remote {
    #[cfg(mobile)]
    pub(super) fn has_unresolved_write(&self) -> bool {
        self.unconfirmed.is_some()
            || self.suspended_unconfirmed
            || self.starting.is_some()
            || !self.detached_mutations.is_empty()
            || matches!(self.flight, Some((_, None, _)))
            || self.direct.has_unresolved_write()
            || self.telegram.has_unresolved_write()
            || self.discord.has_unresolved_write()
            || self.slack.has_unresolved_write()
    }

    pub fn close(&mut self) {
        // Keep the UUID with its pending request. A completed Start only needs a fresh read.
        let starting = self
            .starting
            .take_if(|start| start.flight.2.is_empty() && !start.flight.2.is_closed());
        self.detach_active_mutation();
        #[cfg(mobile)]
        let suspended_unconfirmed = self.unconfirmed.is_some()
            || self.suspended_unconfirmed
            || starting.is_some()
            || !self.detached_mutations.is_empty();
        self.direct.close();
        self.telegram.close();
        self.discord.close();
        self.slack.close();
        let direct = std::mem::take(&mut self.direct);
        let telegram = std::mem::take(&mut self.telegram);
        let discord = std::mem::take(&mut self.discord);
        let slack = std::mem::take(&mut self.slack);
        let mut server = std::mem::take(&mut self.server);
        server.dismiss_picker();
        *self = Self {
            direct,
            telegram,
            discord,
            slack,
            server,
            starting,
            detached_mutations: std::mem::take(&mut self.detached_mutations),
            #[cfg(mobile)]
            suspended_unconfirmed,
            ..Self::default()
        };
    }

    fn cancel_rename(&mut self) {
        if let Some((id, _)) = self.rename_draft.take()
            && matches!(&self.mutation_error, Some((MutationOutcome::Rename(err_id, _), _)) if *err_id == id)
        {
            self.mutation_error = None;
            self.error = None;
        }
    }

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
            && super::ServerOwner::backend_verified(backend)
            && stamp.0 == backend.client_id
            && stamp.1.as_deref() == backend.client.server_identity()
            && stamp.2 == backend.client.drop_generation()
            && stamp.3 == backend.client.stream_drop_epoch()
            && stamp.4
                == prefs
                    .authority_handle()
                    .load(std::sync::atomic::Ordering::SeqCst)
    }

    fn matches_backend(&self, prefs: &Preferences, backend: &Backend) -> bool {
        !prefs.transport_lost()
            && super::ServerOwner::backend_verified(backend)
            && self.owner.as_deref() == Some(backend.client_id.as_str())
            && self.owner_drop_gen == Some(backend.client.drop_generation())
            && self.owner_stream_drop_epoch == Some(backend.client.stream_drop_epoch())
            && self.owner_server.as_deref() == backend.client.server_identity()
            && self.owner_auth_gen
                == prefs
                    .authority_handle()
                    .load(std::sync::atomic::Ordering::SeqCst)
    }

    fn detach_active_mutation(&mut self) {
        self.start_pairing = None;
        if let Some(Starting {
            flight: (stamp, _, receiver),
            ..
        }) = self.starting.take()
        {
            self.detached_mutations.push((stamp.0, stamp.1, receiver));
        }
        if let Some((stamp, None, receiver)) = self.flight.take() {
            self.detached_mutations.push((stamp.0, stamp.1, receiver));
        }
    }

    fn drain_detached_mutations(&mut self) -> bool {
        let before = self.detached_mutations.len();
        self.detached_mutations
            .retain(|(_, _, rx)| rx.try_recv().is_err() && !rx.is_closed());
        self.detached_mutations.len() != before
    }

    fn set_pairing(&mut self, pairing: Pairing, direct: bool) {
        self.copy = Default::default();
        if pairing.remaining().is_zero() {
            self.pairing = None;
            self.error = Some(ErrorText::Key("remoteControl.state.error"));
        } else {
            self.pairing = Some(ActivePairing { pairing, direct });
        }
    }

    fn clear_pairing(&mut self) {
        self.pairing = None;
        self.copy = Default::default();
    }

    fn publish_snapshot(&mut self, status: Status, devices: Option<Vec<Device>>) {
        // Legacy direct links have no ID on either the receipt or the status.
        let replaced = self.pairing.as_ref().is_some_and(|active| {
            if active.direct {
                status.tunnel_pairing_id.is_some() || active.pairing.id != status.direct_pairing_id
            } else {
                !status.enabled
                    || status.direct_pairing_id.is_some()
                    || active.pairing.id != status.tunnel_pairing_id
            }
        });
        if !status.manageable || status.disabled_by_administrator || replaced {
            self.clear_pairing();
        }
        if self
            .direct_origin
            .as_ref()
            .is_some_and(|origin| !status.direct_origins.contains(origin))
        {
            self.direct_origin = None;
        }
        if self.rename_draft.as_ref().is_some_and(|(id, _)| {
            !status.manageable
                || devices.as_ref().is_none_or(|list| {
                    list.iter()
                        .find(|d| d.id == *id)
                        .is_none_or(|d| d.revocation_pending)
                })
        }) {
            self.rename_draft = None;
        }
        self.snapshot = Some((status, devices));
    }

    fn selected_direct_origin<'a>(&'a self, status: &'a Status) -> Option<&'a str> {
        self.direct_origin
            .as_deref()
            .or_else(|| {
                self.server
                    .is_local()
                    .then(|| self.direct.recommended_origin())
                    .flatten()
                    .filter(|origin| {
                        status
                            .direct_origins
                            .iter()
                            .any(|entry| entry.as_str() == *origin)
                    })
            })
            .or_else(|| status.direct_origins.first().map(String::as_str))
    }

    /// A saved server sends this window no events, so a code redeemed in the messaging app
    /// is found by rechecking while it is active.
    fn awaits_saved_bridge_pairing(&self) -> bool {
        !self.server.is_local()
            && (self.telegram.awaits_pairing()
                || self.discord.awaits_pairing()
                || self.slack.awaits_pairing())
    }

    fn sync_status_poll(&mut self, wake: &Waker) {
        let status = self.snapshot.as_ref().map(|(status, _)| status);
        let connecting = self.starting.is_some() || status.is_some_and(|s| s.state.is_connecting());
        let link_id = self.pairing.as_ref().and_then(|p| p.pairing.id.as_ref());
        if !connecting
            && !status.is_some_and(|s| s.enabled)
            && link_id.is_none()
            && !self.awaits_saved_bridge_pairing()
        {
            self.recheck = None;
            self.consecutive_poll_errors = 0;
            return;
        }
        if self.recheck.is_some() || self.flight.is_some() {
            return;
        }
        let (cancel, cancelled) = bounded(1);
        let (out, ready) = bounded(1);
        self.recheck = Some((cancel, ready));
        let mut delay = connecting_poll_delay(self.consecutive_poll_errors);
        if !connecting && !self.awaits_saved_bridge_pairing() {
            delay = delay.max(Duration::from_secs(15));
        }
        let wake = wake.clone();
        platform::spawn(async move {
            if platform::reads::cancellable(&cancelled, platform::sleep(delay))
                .await
                .is_some()
                && out.send(()).await.is_ok()
            {
                wake();
            }
        });
    }
}
