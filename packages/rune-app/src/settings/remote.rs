use super::Preferences;
use crate::{backend::Backend, platform, strings::t};
use codenomad_client::{
    Receiver, Sender, bounded,
    settings::remote::{self, Device, Pairing, Status, TunnelState},
};
use rune::{El, Waker, col, edit::TextEdit};
use rune_theme_codenomad::{
    Space, form_controls, info_trigger,
    layout::{self, Layout, literal_field},
    settings as chrome,
};
use std::{cell::RefCell, rc::Rc, time::Duration};

pub(super) mod approval;
mod direct;
mod pairing_view;
mod qr;
#[cfg(test)]
mod tests;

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

async fn snapshot(backend: &Backend) -> Result<SnapshotRead, remote::Error> {
    let status = remote::status(backend).await?;
    let (devices, devices_error) = if status.manageable {
        match remote::devices(backend).await {
            Ok(devices) => (devices, None),
            Err(err) => (None, Some(err)),
        }
    } else {
        (None, None)
    };
    Ok(SnapshotRead {
        status,
        devices,
        devices_error,
        verified: true,
    })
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
        let direct = std::mem::take(&mut self.direct);
        let mut server = std::mem::take(&mut self.server);
        server.dismiss_picker();
        *self = Self {
            direct,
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

    #[cfg(any(test, not(any(target_arch = "wasm32", mobile))))]
    pub fn dismiss_picker(&mut self) -> bool {
        self.server.dismiss_picker()
    }

    fn active_backend<'a>(&'a self, prefs: &'a Preferences) -> Option<&'a Backend> {
        let filter = |b: &&Backend| {
            prefs.can_retry() && !prefs.transport_lost() && super::ServerOwner::backend_verified(b)
        };
        if self.server.is_local() {
            prefs.backend.as_ref().filter(filter)
        } else {
            self.server.backend().filter(filter)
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

    #[cfg(any(test, target_arch = "wasm32", mobile))]
    pub fn poll(&mut self, prefs: &Preferences, wake: &Waker) -> bool {
        self.poll_with_servers(
            prefs,
            super::opencode::remote::ServersSupport::Unsupported,
            wake,
        )
    }

    pub(super) fn poll_with_servers(
        &mut self,
        prefs: &Preferences,
        servers_support: super::opencode::remote::ServersSupport,
        wake: &Waker,
    ) -> bool {
        let mut changed = self.server.sync(prefs, servers_support, wake);
        let is_local = self.server.is_local();
        let backend_owned = self.active_backend(prefs).cloned();
        let backend = backend_owned.as_ref();
        let owner = backend.map(|backend| backend.client_id.as_str());
        let drop_gen = backend.map(|b| b.client.drop_generation());
        let stream_drop_epoch = backend.map(|b| b.client.stream_drop_epoch());
        let server = backend.and_then(|b| b.client.server_identity());
        let auth_gen = prefs
            .authority_handle()
            .load(std::sync::atomic::Ordering::SeqCst);
        if self.owner.as_deref() != owner {
            self.close();
            if let Some(start) = &self.starting
                && !backend.is_some_and(|b| Self::stamp_matches(prefs, b, &start.flight.0))
            {
                self.detach_active_mutation();
            }
            self.owner = owner.map(str::to_owned);
            self.owner_server = server.map(str::to_owned);
            self.owner_drop_gen = drop_gen;
            self.owner_stream_drop_epoch = stream_drop_epoch;
            self.owner_auth_gen = auth_gen;
            if let Some(backend) = backend {
                self.detached_mutations.retain(|(id, saved, _)| {
                    *id == backend.client_id || (server.is_some() && saved.as_deref() == server)
                });
                self.drain_detached_mutations();
                self.start(prefs, backend, wake, Action::Refresh { explicit: false });
                if is_local {
                    self.direct.poll(prefs, Some(backend), wake);
                }
            }
            return true;
        }
        if let Some(backend) = backend
            && (self.owner_drop_gen != drop_gen
                || self.owner_stream_drop_epoch != stream_drop_epoch
                || self.owner_server.as_deref() != server
                || self.owner_auth_gen != auth_gen)
        {
            self.detach_active_mutation();
            self.flight = None;
            self.recheck = None;
            self.consecutive_poll_errors = 0;
            self.snapshot_verified = false;
            self.devices_verified = false;
            if let Some((_, devices)) = &mut self.snapshot {
                *devices = None;
            }
            self.needs_read = true;
            self.clear_pairing();
            self.direct_origin_open = false;
            if self.owner_server.as_deref() != server {
                self.direct_origin = None;
            }
            self.owner_server = server.map(str::to_owned);
            self.owner_drop_gen = drop_gen;
            self.owner_stream_drop_epoch = stream_drop_epoch;
            self.owner_auth_gen = auth_gen;
            if is_local {
                self.direct.on_unverified();
            }
            self.start(prefs, backend, wake, Action::Refresh { explicit: false });
            if is_local {
                self.direct.refresh(prefs, backend, wake);
            }
            changed = true;
        }
        if self.drain_detached_mutations() {
            self.pending_refresh = true;
            changed = true;
        }
        if self.pending_refresh
            && self.flight.is_none()
            && let Some(backend) = backend
        {
            self.pending_refresh = false;
            self.start(prefs, backend, wake, Action::Refresh { explicit: false });
            changed = true;
        }
        if is_local {
            changed |= self.direct.poll(prefs, backend, wake);
        }
        changed |= self.copy.poll();
        let expired = self
            .pairing
            .as_ref()
            .is_some_and(|active| active.pairing.remaining().is_zero());
        if expired {
            self.clear_pairing();
            changed = true;
        }
        if !self.direct_origin_open
            && self.rename_draft.is_none()
            && let Some((_, timer)) = &self.recheck
            && timer.try_recv().is_ok()
        {
            self.recheck = None;
            if self.flight.is_none()
                && let Some(backend) = backend
            {
                self.start(prefs, backend, wake, Action::Refresh { explicit: false });
                changed = true;
            }
        }
        let is_start = self.starting.as_ref().is_some_and(|start| {
            let rx = &start.flight.2;
            self.flight.is_none() || !rx.is_empty() || rx.is_closed()
        });
        if is_start {
            // A completed Start supersedes any refresh begun while it was connecting.
            self.flight = None;
        }
        let slot = if is_start {
            self.starting.as_ref().map(|start| &start.flight)
        } else {
            self.flight.as_ref()
        };
        let Some((flight_stamp, _, flight)) = slot else {
            return changed;
        };
        let result = match flight.try_recv() {
            Ok(result) => result,
            Err(_) if flight.is_closed() => {
                self.flight = None;
                self.start_pairing = None;
                if is_start {
                    self.starting = None;
                }
                self.snapshot_verified = false;
                self.devices_verified = false;
                self.needs_read = true;
                self.consecutive_poll_errors = self.consecutive_poll_errors.saturating_add(1);
                self.error = Some(ErrorText::Key("remoteControl.state.error"));
                self.sync_status_poll(wake);
                return true;
            }
            Err(_) => return changed,
        };
        let flight_stamp = flight_stamp.clone();
        if is_start {
            self.starting = None;
        } else {
            self.flight = None;
        }
        let current_flight = backend.is_some_and(|b| {
            self.matches_backend(prefs, b) && Self::stamp_matches(prefs, b, &flight_stamp)
        });
        match result {
            Reply::Snapshot(Ok(read), revoke_err) => {
                if !read.verified || !current_flight {
                    self.start_pairing = None;
                    self.snapshot_verified = false;
                    self.devices_verified = false;
                    self.needs_read = true;
                    self.consecutive_poll_errors = self.consecutive_poll_errors.saturating_add(1);
                    self.clear_pairing();
                    self.error = Some(ErrorText::Key("remoteControl.state.error"));
                    self.sync_status_poll(wake);
                    return true;
                }
                self.consecutive_poll_errors = 0;
                match self.unconfirmed.as_mut() {
                    Some(Mutation::Revoke(id, stored)) if revoke_err.is_some() => {
                        let err = revoke_err.unwrap();
                        let err_text = ErrorText::from_remote(err, "remoteControl.state.error");
                        *stored = Some(err_text.clone());
                        self.mutation_error = Some((MutationOutcome::Revoke(id.clone()), err_text));
                    }
                    Some(Mutation::Rename(id, expected, stored)) if revoke_err.is_some() => {
                        let err = revoke_err.unwrap();
                        let err_text = ErrorText::from_remote(err, "remoteControl.state.error");
                        *stored = Some(err_text.clone());
                        self.mutation_error = Some((
                            MutationOutcome::Rename(id.clone(), expected.clone()),
                            err_text,
                        ));
                    }
                    _ => {}
                }
                let status = read.status;
                let devices = if !status.manageable {
                    None
                } else if read.devices_error.is_some() {
                    self.devices_verified
                        .then(|| self.snapshot.as_ref().and_then(|(_, d)| d.clone()))
                        .flatten()
                } else {
                    read.devices
                };
                self.devices_verified =
                    !status.manageable || (read.devices_error.is_none() && devices.is_some());
                self.needs_read = matches!(
                    self.unconfirmed,
                    Some(Mutation::Revoke(_, _) | Mutation::Rename(_, _, _))
                ) && (read.devices_error.is_some() || devices.is_none());
                self.snapshot_verified = !self.needs_read;
                #[cfg(mobile)]
                if self.snapshot_verified && self.devices_verified {
                    self.suspended_unconfirmed =
                        !self.detached_mutations.is_empty() || self.pending_refresh;
                }
                if self.needs_read {
                    let stored = self
                        .mutation_error
                        .as_ref()
                        .map(|(_, e)| e.clone())
                        .or_else(|| match &self.unconfirmed {
                            Some(Mutation::Revoke(_, err) | Mutation::Rename(_, _, err)) => {
                                err.clone()
                            }
                            _ => None,
                        });
                    self.error = stored
                        .clone()
                        .filter(|err| matches!(err, ErrorText::Raw(_)))
                        .or_else(|| {
                            read.devices_error
                                .map(|err| ErrorText::from_remote(err, "remoteControl.state.error"))
                        })
                        .or(stored)
                        .or(Some(ErrorText::Key("remoteControl.state.error")));
                } else {
                    if let Some(mutation) = self.unconfirmed.take() {
                        let outcome = mutation.outcome();
                        if outcome.confirmed(
                            &status,
                            devices.as_deref(),
                            read.devices_error.is_some(),
                        ) {
                            if let Mutation::Rename(id, _, _) = &mutation
                                && self
                                    .rename_draft
                                    .as_ref()
                                    .is_some_and(|(draft_id, _)| draft_id == id)
                            {
                                self.rename_draft = None;
                            }
                        } else if self.mutation_error.is_none() {
                            let err_text = match mutation {
                                Mutation::Revoke(_, Some(err))
                                | Mutation::Rename(_, _, Some(err)) => err,
                                _ => ErrorText::Key("remoteControl.state.error"),
                            };
                            self.mutation_error = Some((outcome, err_text));
                        }
                    }
                    if let Some((outcome, err)) = &self.mutation_error
                        && (self.explicit_refresh || !matches!(err, ErrorText::Raw(_)))
                        && (outcome.confirmed(
                            &status,
                            devices.as_deref(),
                            read.devices_error.is_some(),
                        ) || (self.explicit_refresh
                            && read.devices_error.is_none()
                            && matches!(outcome, MutationOutcome::Rename(_, _))))
                    {
                        self.mutation_error = None;
                    }
                    self.explicit_refresh = false;
                    let explicit_mutation = self
                        .mutation_error
                        .as_ref()
                        .map(|(_, err)| err.clone())
                        .filter(|err| matches!(err, ErrorText::Raw(_)));
                    self.error = explicit_mutation
                        .or_else(|| {
                            read.devices_error
                                .map(|err| ErrorText::from_remote(err, "remoteControl.state.error"))
                        })
                        .or_else(|| self.mutation_error.as_ref().map(|(_, err)| err.clone()));
                }
                self.publish_snapshot(status, devices);
                if let Some(started) = self.start_pairing.take()
                    && self.snapshot.as_ref().is_some_and(|(status, _)| {
                        status.manageable
                            && !status.disabled_by_administrator
                            && status.enabled
                            && status.remote_url == started.status.remote_url
                            && started.pairing.id == status.tunnel_pairing_id
                    })
                {
                    self.set_pairing(started.pairing, false);
                }
            }
            Reply::Snapshot(Err(err), revoke_err) => {
                self.start_pairing = None;
                self.snapshot_verified = false;
                self.devices_verified = false;
                self.needs_read = true;
                self.consecutive_poll_errors = self.consecutive_poll_errors.saturating_add(1);
                if !current_flight {
                    self.unconfirmed = None;
                    self.clear_pairing();
                    self.error = Some(ErrorText::Key("remoteControl.state.error"));
                } else {
                    match self.unconfirmed.as_mut() {
                        Some(Mutation::Revoke(id, stored)) if revoke_err.is_some() => {
                            let err = revoke_err.unwrap();
                            let err_text = ErrorText::from_remote(err, "remoteControl.state.error");
                            *stored = Some(err_text.clone());
                            self.mutation_error =
                                Some((MutationOutcome::Revoke(id.clone()), err_text));
                        }
                        Some(Mutation::Rename(id, expected, stored)) if revoke_err.is_some() => {
                            let err = revoke_err.unwrap();
                            let err_text = ErrorText::from_remote(err, "remoteControl.state.error");
                            *stored = Some(err_text.clone());
                            self.mutation_error = Some((
                                MutationOutcome::Rename(id.clone(), expected.clone()),
                                err_text,
                            ));
                        }
                        _ => {}
                    }
                    let stored = self.mutation_error.as_ref().map(|(_, err)| err.clone());
                    self.error = stored
                        .filter(|err| matches!(err, ErrorText::Raw(_)))
                        .or_else(|| Some(ErrorText::from_remote(err, "remoteControl.state.error")));
                }
            }
            Reply::Started(Ok(started)) => {
                self.unconfirmed = None;
                self.mutation_error = None;
                if !current_flight {
                    self.snapshot_verified = false;
                    self.devices_verified = false;
                    self.needs_read = true;
                    self.consecutive_poll_errors = self.consecutive_poll_errors.saturating_add(1);
                    self.clear_pairing();
                    self.error = Some(ErrorText::Key("remoteControl.state.error"));
                } else if let Some(backend) = backend {
                    self.consecutive_poll_errors = 0;
                    // A Stop in another window may have invalidated the Start receipt.
                    self.start_pairing = Some(started);
                    self.start(prefs, backend, wake, Action::Refresh { explicit: false });
                }
            }
            Reply::Started(Err(err)) => {
                self.unconfirmed = Some(Mutation::Start);
                self.consecutive_poll_errors = self.consecutive_poll_errors.saturating_add(1);
                let err_text = if current_flight {
                    ErrorText::from_remote(err, "remoteControl.state.error")
                } else {
                    ErrorText::Key("remoteControl.state.error")
                };
                if current_flight {
                    self.mutation_error = Some((MutationOutcome::Start, err_text.clone()));
                }
                self.error = Some(err_text);
                if let Some(backend) = backend.filter(|b| self.matches_backend(prefs, b)) {
                    self.start(prefs, backend, wake, Action::Refresh { explicit: false });
                } else {
                    self.unconfirmed = None;
                    self.snapshot_verified = false;
                    self.devices_verified = false;
                    self.needs_read = true;
                    self.clear_pairing();
                }
            }
            Reply::Status(Ok(status)) => {
                let mutation = self.unconfirmed.take();
                self.mutation_error = None;
                if !current_flight {
                    self.snapshot_verified = false;
                    self.devices_verified = false;
                    self.needs_read = true;
                    self.consecutive_poll_errors = self.consecutive_poll_errors.saturating_add(1);
                    self.clear_pairing();
                    self.error = Some(ErrorText::Key("remoteControl.state.error"));
                } else {
                    self.consecutive_poll_errors = 0;
                    self.needs_read = false;
                    self.snapshot_verified = true;
                    self.error = None;
                    if matches!(mutation, Some(Mutation::Stop))
                        && self.pairing.as_ref().is_some_and(|p| !p.direct)
                    {
                        self.clear_pairing();
                    }
                    let devices = if status.manageable {
                        self.snapshot.as_ref().and_then(|(_, d)| d.clone())
                    } else {
                        self.devices_verified = true;
                        None
                    };
                    self.publish_snapshot(status, devices);
                }
            }
            Reply::Status(Err(err)) => {
                self.consecutive_poll_errors = self.consecutive_poll_errors.saturating_add(1);
                let err_text = if current_flight {
                    ErrorText::from_remote(err, "remoteControl.state.error")
                } else {
                    ErrorText::Key("remoteControl.state.error")
                };
                if current_flight
                    && let Some(outcome) = self.unconfirmed.as_ref().map(Mutation::outcome)
                {
                    self.mutation_error = Some((outcome, err_text.clone()));
                }
                self.error = Some(err_text);
                if let Some(backend) = backend.filter(|b| self.matches_backend(prefs, b)) {
                    self.start(prefs, backend, wake, Action::Refresh { explicit: false });
                } else {
                    self.unconfirmed = None;
                    self.snapshot_verified = false;
                    self.devices_verified = false;
                    self.needs_read = true;
                    self.clear_pairing();
                }
            }
            Reply::Pairing(Ok((pairing, direct))) => {
                self.unconfirmed = None;
                self.mutation_error = None;
                if !current_flight {
                    self.snapshot_verified = false;
                    self.devices_verified = false;
                    self.needs_read = true;
                    self.consecutive_poll_errors = self.consecutive_poll_errors.saturating_add(1);
                    self.clear_pairing();
                    self.error = Some(ErrorText::Key("remoteControl.state.error"));
                } else {
                    self.consecutive_poll_errors = 0;
                    self.needs_read = false;
                    self.snapshot_verified = true;
                    self.error = None;
                    self.set_pairing(pairing, direct);
                }
            }
            Reply::Pairing(Err(err)) => {
                self.consecutive_poll_errors = self.consecutive_poll_errors.saturating_add(1);
                let err_text = if current_flight {
                    ErrorText::from_remote(err, "remoteControl.state.error")
                } else {
                    ErrorText::Key("remoteControl.state.error")
                };
                if current_flight {
                    self.mutation_error = Some((MutationOutcome::Pair, err_text.clone()));
                }
                self.error = Some(err_text);
                if let Some(backend) = backend.filter(|b| self.matches_backend(prefs, b)) {
                    self.start(prefs, backend, wake, Action::Refresh { explicit: false });
                } else {
                    self.unconfirmed = None;
                    self.snapshot_verified = false;
                    self.devices_verified = false;
                    self.needs_read = true;
                    self.clear_pairing();
                }
            }
        }
        if self.pending_refresh
            && self.flight.is_none()
            && let Some(backend) = backend.filter(|b| self.matches_backend(prefs, b))
        {
            self.pending_refresh = false;
            self.start(prefs, backend, wake, Action::Refresh { explicit: false });
        }
        self.sync_status_poll(wake);
        true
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

    fn sync_status_poll(&mut self, wake: &Waker) {
        let status = self.snapshot.as_ref().map(|(status, _)| status);
        let connecting = self.starting.is_some() || status.is_some_and(|s| s.state.is_connecting());
        let link_id = self.pairing.as_ref().and_then(|p| p.pairing.id.as_ref());
        if !connecting && !status.is_some_and(|s| s.enabled) && link_id.is_none() {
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
        if !connecting {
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

    fn start(&mut self, prefs: &Preferences, backend: &Backend, wake: &Waker, action: Action) {
        if !self.matches_backend(prefs, backend) {
            return;
        }
        let action = if matches!(action, Action::Stop)
            && let Some(start) = self.starting.take()
        {
            self.flight = None;
            Action::CancelStart(start.id)
        } else {
            action
        };
        let is_refresh = matches!(action, Action::Refresh { .. });
        let is_cancel = matches!(action, Action::CancelStart(..));
        if self.flight.is_some() || (self.starting.is_some() && !is_refresh) {
            return;
        }
        if !is_refresh
            && !is_cancel
            && (!self.snapshot_verified || self.needs_read || !self.detached_mutations.is_empty())
        {
            return;
        }
        let eligible = match &action {
            Action::Refresh { .. } => true,
            Action::CancelStart(..) => true,
            Action::Start => self.snapshot.as_ref().is_some_and(|(status, _)| {
                status.manageable && !status.disabled_by_administrator && !status.enabled
            }),
            Action::Stop => self
                .snapshot
                .as_ref()
                .is_some_and(|(status, _)| can_stop(status)),
            Action::SetPreviews(_) => self
                .snapshot
                .as_ref()
                .is_some_and(|(status, _)| status.manageable && !status.disabled_by_administrator),
            Action::PairTunnel => self.snapshot.as_ref().is_some_and(|(status, _)| {
                status.manageable
                    && !status.disabled_by_administrator
                    && status.enabled
                    && status.state == TunnelState::Connected
                    && status.remote_url.is_some()
            }),
            Action::PairDirect => self.snapshot.as_ref().is_some_and(|(status, _)| {
                status.manageable
                    && !status.disabled_by_administrator
                    && self.selected_direct_origin(status).is_some()
            }),
            Action::Revoke(id) => {
                self.devices_verified
                    && self.snapshot.as_ref().is_some_and(|(status, devices)| {
                        status.manageable
                            && devices.as_ref().is_some_and(|devices| {
                                devices.iter().any(|device| device.id == *id)
                            })
                    })
            }
            Action::Rename(id, name) => {
                self.devices_verified
                    && codenomad_client::pairing::validate_device_name(name).is_some()
                    && self.snapshot.as_ref().is_some_and(|(status, devices)| {
                        status.manageable
                            && devices.as_ref().is_some_and(|devices| {
                                devices
                                    .iter()
                                    .any(|device| device.id == *id && !device.revocation_pending)
                            })
                    })
            }
        };
        if !eligible {
            return;
        }
        self.direct_origin_open = false;
        self.recheck = None;
        if matches!(action, Action::Refresh { explicit: true } | Action::Start) {
            self.consecutive_poll_errors = 0;
        }
        if !is_refresh {
            self.mutation_error = None;
            self.error = None;
        }
        self.explicit_refresh = matches!(action, Action::Refresh { explicit: true });
        let flight_stamp = Self::current_stamp(prefs, backend);
        let expected_server = flight_stamp.1.clone();
        let verify_start = self.start_pairing.is_some();
        let prepared_gen = flight_stamp.2;
        let prepared_stream_epoch = flight_stamp.3;
        let prefs_auth = prefs.authority_handle();
        let prefs_gen = flight_stamp.4;
        let pairing_origin = self.snapshot.as_ref().and_then(|(status, _)| match action {
            Action::PairDirect => self.selected_direct_origin(status).map(str::to_owned),
            Action::PairTunnel => status.remote_url.clone(),
            _ => None,
        });
        let (cancel, cancelled) = bounded(1);
        let (out, input) = bounded(1);
        let start_id = if matches!(action, Action::Start) {
            let Ok(id) = codenomad_client::http::random_uuid_v4() else {
                self.error = Some(ErrorText::Key("remoteControl.state.error"));
                return;
            };
            self.starting = Some(Starting {
                id: id.clone(),
                flight: (flight_stamp, None, input),
            });
            self.sync_status_poll(wake);
            Some(id)
        } else {
            self.flight = Some((flight_stamp, is_refresh.then_some(cancel), input));
            None
        };
        let (backend, wake) = (backend.clone(), wake.clone());
        match &action {
            Action::Start => {}
            Action::Stop | Action::CancelStart(..) => self.unconfirmed = Some(Mutation::Stop),
            Action::SetPreviews(enabled) => {
                self.unconfirmed = Some(Mutation::SetPreviews(*enabled))
            }
            Action::PairTunnel | Action::PairDirect => {
                self.clear_pairing();
                self.unconfirmed = Some(Mutation::Pair);
            }
            Action::Revoke(id) => self.unconfirmed = Some(Mutation::Revoke(id.clone(), None)),
            Action::Rename(id, name) => {
                let expected = codenomad_client::pairing::validate_device_name(name)
                    .unwrap_or_else(|| name.trim().to_owned());
                self.unconfirmed = Some(Mutation::Rename(id.clone(), expected, None));
            }
            Action::Refresh { .. } => {}
        }
        #[cfg(mobile)]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            let still_ok = || {
                prefs_auth.load(std::sync::atomic::Ordering::SeqCst) == prefs_gen
                    && backend.client.drop_generation() == prepared_gen
                    && backend.client.stream_drop_epoch() == prepared_stream_epoch
                    && super::ServerOwner::backend_verified(&backend)
                    && expected_server
                        .as_deref()
                        .is_none_or(|id| backend.client.server_identity() == Some(id))
            };
            let attest = || async {
                still_ok()
                    && (!backend.client.tracks_server_attestation()
                        || backend.attest_server().await.is_ok())
                    && still_ok()
            };
            #[cfg(mobile)]
            let marker_ok = if matches!(action, Action::Refresh { .. }) {
                true
            } else {
                crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                    .await
                    .is_ok()
            };
            #[cfg(not(mobile))]
            let marker_ok = true;
            let attest_ref = &attest;
            let sanitize_err = |err: remote::Error| async move {
                match err {
                    remote::Error::Server(msg) if attest_ref().await => remote::Error::Server(msg),
                    remote::Error::Server(_) => remote::Error::Transport,
                    other => other,
                }
            };
            let result = if !marker_ok {
                match action {
                    Action::Start => Reply::Started(Err(remote::Error::Transport)),
                    Action::Stop | Action::CancelStart(..) | Action::SetPreviews(_) => {
                        Reply::Status(Err(remote::Error::Transport))
                    }
                    Action::PairTunnel | Action::PairDirect => {
                        Reply::Pairing(Err(remote::Error::Transport))
                    }
                    Action::Revoke(_) | Action::Rename(_, _) | Action::Refresh { .. } => {
                        Reply::Snapshot(Err(remote::Error::Transport), None)
                    }
                }
            } else {
                match action {
                    Action::Refresh { .. } => {
                        let task = async {
                            if !attest().await {
                                return Err(remote::Error::Transport);
                            }
                            match snapshot(&backend).await {
                                Ok(mut read) => {
                                    read.verified = attest().await;
                                    if read.verified && verify_start {
                                        // The final status ties the active link to the attested server.
                                        read.status = remote::status(&backend)
                                            .await
                                            .map_err(|_| remote::Error::Transport)?;
                                        read.verified = still_ok()
                                            && expected_server.as_deref().is_none_or(|expected| {
                                                read.status.server_id.as_deref().map_or(
                                                    read.status.tunnel_pairing_id.is_none(),
                                                    |server| server == expected,
                                                )
                                            });
                                    }
                                    if !read.verified {
                                        read.devices_error =
                                            read.devices_error.map(|_| remote::Error::Transport);
                                    }
                                    Ok(read)
                                }
                                Err(err) => Err(sanitize_err(err).await),
                            }
                        };
                        let Some(result) = platform::reads::cancellable(&cancelled, task).await
                        else {
                            return;
                        };
                        Reply::Snapshot(result, None)
                    }
                    Action::Start => {
                        if let Some(id) = start_id.filter(|_| still_ok())
                            && attest().await
                        {
                            match remote::start(&backend, &id).await {
                                Ok(started) if attest().await => Reply::Started(Ok(started)),
                                Ok(_) => Reply::Started(Err(remote::Error::Transport)),
                                Err(err) => Reply::Started(Err(sanitize_err(err).await)),
                            }
                        } else {
                            Reply::Started(Err(remote::Error::Transport))
                        }
                    }
                    action @ (Action::Stop | Action::CancelStart(..)) => {
                        let result = if !attest().await {
                            Err(remote::Error::Transport)
                        } else if let Action::CancelStart(id) = action {
                            remote::cancel_start(&backend, &id).await
                        } else {
                            remote::stop(&backend).await
                        };
                        match result {
                            Ok(status) if attest().await => Reply::Status(Ok(status)),
                            Ok(_) => Reply::Status(Err(remote::Error::Transport)),
                            Err(err) => Reply::Status(Err(sanitize_err(err).await)),
                        }
                    }
                    Action::SetPreviews(enabled) => {
                        if !attest().await {
                            Reply::Status(Err(remote::Error::Transport))
                        } else {
                            match remote::set_previews(&backend, enabled).await {
                                Ok(status) if attest().await => Reply::Status(Ok(status)),
                                Ok(_) => Reply::Status(Err(remote::Error::Transport)),
                                Err(err) => Reply::Status(Err(sanitize_err(err).await)),
                            }
                        }
                    }
                    Action::PairTunnel | Action::PairDirect => {
                        let direct = matches!(action, Action::PairDirect);
                        if !attest().await {
                            Reply::Pairing(Err(remote::Error::Transport))
                        } else {
                            match pairing_origin {
                                Some(origin) => {
                                    let requested_origin = direct.then_some(origin.as_str());
                                    match remote::pairing(&backend, requested_origin, &origin).await
                                    {
                                        Ok(p) if attest().await => Reply::Pairing(Ok((p, direct))),
                                        Ok(_) => Reply::Pairing(Err(remote::Error::Transport)),
                                        Err(err) => Reply::Pairing(Err(sanitize_err(err).await)),
                                    }
                                }
                                None => Reply::Pairing(Err(remote::Error::InvalidResponse)),
                            }
                        }
                    }
                    Action::Revoke(id) => {
                        if !attest().await {
                            Reply::Snapshot(Err(remote::Error::Transport), None)
                        } else {
                            let revoke_err = match remote::revoke(&backend, &id).await {
                                Ok(()) => None,
                                Err(err) => Some(sanitize_err(err).await),
                            };
                            let snap = if attest().await {
                                match snapshot(&backend).await {
                                    Ok(mut read) => {
                                        read.verified = attest().await;
                                        if !read.verified {
                                            read.devices_error = read
                                                .devices_error
                                                .map(|_| remote::Error::Transport);
                                        }
                                        Ok(read)
                                    }
                                    Err(err) => Err(sanitize_err(err).await),
                                }
                            } else {
                                Err(remote::Error::Transport)
                            };
                            Reply::Snapshot(snap, revoke_err)
                        }
                    }
                    Action::Rename(id, name) => {
                        if !attest().await {
                            Reply::Snapshot(Err(remote::Error::Transport), None)
                        } else {
                            let rename_err = match remote::rename_device(&backend, &id, &name).await
                            {
                                Ok(_) => None,
                                Err(err) => Some(sanitize_err(err).await),
                            };
                            let snap = if attest().await {
                                match snapshot(&backend).await {
                                    Ok(mut read) => {
                                        read.verified = attest().await;
                                        if !read.verified {
                                            read.devices_error = read
                                                .devices_error
                                                .map(|_| remote::Error::Transport);
                                        }
                                        Ok(read)
                                    }
                                    Err(err) => Err(sanitize_err(err).await),
                                }
                            } else {
                                Err(remote::Error::Transport)
                            };
                            Reply::Snapshot(snap, rename_err)
                        }
                    }
                }
            };
            let expiry = match &result {
                Reply::Pairing(Ok((value, _))) => Some(value.remaining()),
                Reply::Started(Ok(started)) => Some(started.pairing.remaining()),
                _ => None,
            };
            if out.send(result).await.is_ok() {
                wake();
                if let Some(delay) = expiry {
                    platform::sleep(delay).await;
                    wake();
                }
            }
        });
    }

    #[cfg(test)]
    pub fn view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut Self>,
        edit: fn(&mut S) -> &mut Self,
    ) -> El {
        self.view_with_servers(
            shared,
            super::opencode::remote::ServersSupport::Unsupported,
            layers,
            access,
            edit,
        )
    }

    #[cfg(any(test, not(any(target_arch = "wasm32", mobile))))]
    pub(super) fn view_with_servers<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        servers_support: super::opencode::remote::ServersSupport,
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

    pub fn view_gated<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        host_ready: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut Self>,
        approval_access: fn(&mut S) -> Option<&mut Self>,
        edit: fn(&mut S) -> &mut Self,
    ) -> El {
        let prefs = shared.borrow();
        let is_local = self.server.is_local();
        let busy = self.flight.is_some() || !self.detached_mutations.is_empty();
        let starting = self.starting.is_some();
        let available = host_ready
            && prefs.can_retry()
            && self
                .active_backend(&prefs)
                .is_some_and(|backend| self.matches_backend(&prefs, backend));
        let approval_available = is_local
            && prefs.can_retry()
            && !prefs.transport_lost()
            && prefs.device_approval.available();
        let control = |label: &str, primary: bool, extra_disabled: bool, action: Action| {
            let shared = shared.clone();
            let cancel_start = starting && matches!(action, Action::Stop);
            let needs_devices = matches!(action, Action::Revoke(_) | Action::Rename(_, _));
            let disabled = !available
                || extra_disabled
                || (!cancel_start
                    && (busy
                        || starting
                        || self.needs_read
                        || !self.snapshot_verified
                        || (needs_devices && !self.devices_verified)));
            let icon = match &action {
                Action::Start | Action::PairTunnel | Action::PairDirect => {
                    Some(chrome::ActionIcon::Link)
                }
                Action::Stop => Some(chrome::ActionIcon::Unplug),
                _ => None,
            };
            let press = move |s: &mut S| {
                let Some(state) = access(s) else {
                    return;
                };
                let prefs = shared.borrow();
                let Some(backend) = state.active_backend(&prefs).cloned() else {
                    return;
                };
                let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref()) else {
                    return;
                };
                state.start(&prefs, &backend, wake, action.clone());
            };
            match (primary, icon) {
                (true, Some(icon)) => chrome::primary_action_icon(label, icon, disabled, press),
                (false, Some(icon)) => chrome::secondary_action_icon(label, icon, disabled, press),
                (true, None) => chrome::primary_action(label, disabled, press),
                (false, None) => chrome::secondary_action(label, disabled, press),
            }
        };
        let refresh_shared = shared.clone();
        let refresh = chrome::refresh_icon_button(
            t("remoteControl.refresh"),
            !(available || approval_available) || busy,
            move |s: &mut S| {
                if is_local && approval_access(s).is_some() {
                    let mut prefs = refresh_shared.borrow_mut();
                    prefs.device_approval.invalidate();
                    if let Some(wake) = &prefs.main_wake {
                        wake();
                    }
                }
                let Some(state) = access(s).filter(|_| host_ready) else {
                    return;
                };
                let prefs = refresh_shared.borrow();
                let Some(backend) = state.active_backend(&prefs).cloned() else {
                    return;
                };
                let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref()) else {
                    return;
                };
                state.start(&prefs, &backend, wake, Action::Refresh { explicit: true });
            },
        )
        .key("remote-control-refresh");
        let mut rc = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::remote_header(
                t("remoteControl.title"),
                t("remoteControl.description"),
                chrome::server_scope_badge(t("settings.scope.server")),
                refresh,
            ));

        let mut devices_card = None;
        if let Some((status, devices)) = self.snapshot.as_ref().filter(|_| available) {
            let display_state = if (starting || self.start_pairing.is_some()) && !status.enabled {
                TunnelState::Connecting
            } else {
                status.state
            };
            let state_key = if status.disabled_by_administrator {
                "remoteControl.state.disabled"
            } else {
                display_state.i18n_key()
            };
            let disabled_info = status.disabled_by_administrator.then(|| {
                info_trigger::tip(
                    t("remoteControl.state.disabled"),
                    t("remoteControl.disabled.info"),
                    self.disabled_info_open,
                    move |s: &mut S| {
                        if let Some(state) = access(s) {
                            state.disabled_info_open = !state.disabled_info_open;
                        }
                    },
                )
                .key("remote-control-disabled-info")
            });
            let (subtitle, subtitle_is_url) = if !status.manageable {
                (t("remoteControl.status.hostOnly"), false)
            } else if let Some(url) = status.remote_url.as_deref() {
                (url, true)
            } else {
                (t("remoteControl.status.localOnly"), false)
            };
            let tone = if status.disabled_by_administrator {
                "stopped"
            } else if display_state == TunnelState::Connected {
                "connected"
            } else if display_state.is_connecting() {
                "connecting"
            } else if display_state == TunnelState::Error {
                "error"
            } else {
                "stopped"
            };
            rc = rc.child(chrome::remote_status_card(
                tone,
                t(state_key),
                disabled_info,
                subtitle,
                subtitle_is_url,
            ));
            if let Some(err) = status.error.as_deref().filter(|err| {
                display_state == TunnelState::Error
                    && self
                        .error
                        .as_ref()
                        .is_none_or(|shown| shown.as_str() != *err)
            }) {
                rc = rc.child(rune_theme_codenomad::feedback::inline_error(err));
            }

            if status.manageable && !status.disabled_by_administrator {
                let can_manage_tunnel = status.can_manage_tunnel();
                let mut actions = layout::action_row();
                let mut has_action = false;
                if status.enabled || starting {
                    actions = actions.child(
                        control(
                            t("remoteControl.newLink"),
                            true,
                            status.state != TunnelState::Connected || status.remote_url.is_none(),
                            Action::PairTunnel,
                        )
                        .key("remote-control-new-link"),
                    );
                    has_action = true;
                } else if can_manage_tunnel {
                    actions = actions.child(
                        control(t("remoteControl.start"), true, false, Action::Start)
                            .key("remote-control-start"),
                    );
                    has_action = true;
                }
                if can_manage_tunnel && (starting || can_stop(status)) {
                    actions = actions.child(
                        control(t("remoteControl.stop"), false, false, Action::Stop)
                            .key("remote-control-stop"),
                    );
                    has_action = true;
                }
                if has_action {
                    rc = rc.child(actions);
                }

                let mut origins: Vec<_> =
                    status.direct_origins.iter().map(String::as_str).collect();
                if is_local && let Some(recommended) = self.direct.recommended_origin() {
                    origins.sort_by_key(|origin| *origin != recommended);
                }
                if let Some(origin) = self.selected_direct_origin(status) {
                    let disabled = busy || starting || self.needs_read || !self.snapshot_verified;
                    let origin_label = t("remoteControl.direct.origin");
                    let picker = chrome::wide_stepping_picker(
                        "remote-direct-origin",
                        origin_label,
                        &origins,
                    )
                    .current(Some(origin))
                    .disabled(disabled)
                    .open(self.direct_origin_open && !disabled)
                    .on_toggle(move |s: &mut S| {
                        if let Some(state) = access(s) {
                            state.direct_origin_open = !state.direct_origin_open;
                        }
                    })
                    .on_close(move |s: &mut S| {
                        if let Some(state) = access(s) {
                            state.direct_origin_open = false;
                        }
                    })
                    .on_choose(move |s: &mut S, chosen, _| {
                        if let Some(state) = access(s)
                            && state.flight.is_none()
                            && state.starting.is_none()
                            && state.snapshot_verified
                            && state.snapshot.as_ref().is_some_and(|(status, _)| {
                                status.direct_origins.iter().any(|origin| origin == chosen)
                            })
                        {
                            state.direct_origin = Some(chosen.to_owned());
                            state.direct_origin_open = false;
                        }
                    });
                    let link_label = t("remoteControl.direct.newLink");
                    rc = rc.child(chrome::remote_direct_pairing_row(
                        t("remoteControl.direct.title"),
                        chrome::build_stacked_picker(picker, layers),
                        control(link_label, true, false, Action::PairDirect)
                            .label(&format!("{link_label} · {origin}"))
                            .key("remote-direct-new-link"),
                    ));
                }

                let previews_next = !status.previews;
                let previews_shared = shared.clone();
                let previews_info = info_trigger::tip(
                    t("remoteControl.previews.title"),
                    t("remoteControl.previews.info"),
                    self.previews_info_open,
                    move |s: &mut S| {
                        if let Some(state) = access(s) {
                            state.previews_info_open = !state.previews_info_open;
                        }
                    },
                )
                .key("remote-control-previews-info");
                let previews_switch = rune_theme_codenomad::selection_controls::Switch::new(
                    t("remoteControl.previews.title"),
                    status.previews,
                )
                .disabled(
                    !available || busy || starting || self.needs_read || !self.snapshot_verified,
                )
                .on_toggle(move |s: &mut S| {
                    let Some(state) = access(s) else { return };
                    let prefs = previews_shared.borrow();
                    if let Some(backend) = state.active_backend(&prefs).cloned()
                        && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                    {
                        state.start(&prefs, &backend, wake, Action::SetPreviews(previews_next));
                    }
                })
                .build()
                .key("remote-control-previews-switch");
                rc = rc.child(chrome::setting_row_with_info(
                    t("remoteControl.previews.title"),
                    Some(previews_info),
                    previews_switch,
                ));
            }

            if status.manageable
                && let Some(devices) = devices
            {
                let mut list =
                    col()
                        .full_width()
                        .separate(Space::Sm)
                        .child(chrome::heading_with_icon(
                            "shield-check",
                            t("remoteControl.devices.title"),
                        ));
                if devices.is_empty() {
                    list = list.child(rune_theme_codenomad::feedback::empty_box(t(
                        "remoteControl.devices.empty",
                    )));
                }
                for device in devices {
                    let origin = device.origin.as_ref().map_or_else(
                        || t("remoteControl.devices.tunnel").to_owned(),
                        |origin| t("remoteControl.devices.direct").replace("{origin}", origin),
                    );
                    let origin = if let Some(name) = &device.invitation_name {
                        let invitation =
                            t("remoteControl.devices.viaInvitation").replace("{name}", name);
                        format!("{origin} · {invitation}")
                    } else {
                        origin
                    };
                    let uncertain = device.revocation_pending
                        || (self.needs_read
                            && matches!(&self.unconfirmed, Some(Mutation::Revoke(id, _)) if *id == device.id));
                    let detail = if uncertain {
                        t("remoteControl.devices.revocationPending").to_owned()
                    } else {
                        t("remoteControl.devices.lastSeen")
                            .replace("{time}", &pairing_view::last_seen(&device.last_seen_at))
                    };
                    let revoke = t("remoteControl.devices.revoke");
                    let rename_label = t("remoteControl.devices.rename");
                    let approved = device
                        .approved_by
                        .as_ref()
                        .map(|name| approval::approved_by(name));
                    let can_edit_device = available
                        && !busy
                        && !starting
                        && !self.needs_read
                        && self.snapshot_verified
                        && self.devices_verified
                        && !uncertain;
                    let actions = if let Some((_, draft)) = self
                        .rename_draft
                        .as_ref()
                        .filter(|(id, _)| *id == device.id)
                    {
                        let valid_name =
                            codenomad_client::pairing::validate_device_name(&draft.text)
                                .filter(|clean| clean != &device.name);
                        let edit_id = device.id.clone();
                        let submit_id = device.id.clone();
                        let submit_name = valid_name.clone();
                        let submit_shared = shared.clone();
                        let submit_allowed = can_edit_device && valid_name.is_some();
                        let input = form_controls::build_text_input(
                            literal_field(draft)
                                .label(rename_label)
                                .disabled(!can_edit_device)
                                .on_edit(move |s: &mut S| {
                                    let remote = edit(s);
                                    if remote
                                        .rename_draft
                                        .as_ref()
                                        .is_none_or(|(id, _)| *id != edit_id)
                                    {
                                        remote.rename_draft =
                                            Some((edit_id.clone(), TextEdit::default()));
                                    }
                                    &mut remote.rename_draft.as_mut().unwrap().1
                                })
                                .on_submit(move |s: &mut S, _| {
                                    let Some(name) = submit_name.clone().filter(|_| submit_allowed)
                                    else {
                                        return;
                                    };
                                    let Some(state) = access(s) else { return };
                                    let prefs = submit_shared.borrow();
                                    if let Some(backend) = state.active_backend(&prefs).cloned()
                                        && let Some(wake) =
                                            prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                                    {
                                        state.start(
                                            &prefs,
                                            &backend,
                                            wake,
                                            Action::Rename(submit_id.clone(), name),
                                        );
                                    }
                                }),
                        )
                        .on_key(move |s: &mut S, event, tx| {
                            if event.key == rune::Key::Escape
                                && event.mods == rune::Mods::default()
                                && !tx.key_repeat()
                                && let Some(state) = access(s)
                            {
                                state.cancel_rename();
                                true
                            } else {
                                false
                            }
                        })
                        .key(&format!("remote-device-rename-input-{}", device.id));
                        let save_btn = control(
                            t("settings.memory.save"),
                            true,
                            valid_name.is_none(),
                            Action::Rename(device.id.clone(), valid_name.unwrap_or_default()),
                        )
                        .key(&format!("remote-device-rename-save-{}", device.id));
                        let cancel_btn = chrome::secondary_action(
                            t("settings.memory.cancel"),
                            false,
                            move |s: &mut S| {
                                if let Some(state) = access(s) {
                                    state.cancel_rename();
                                }
                            },
                        )
                        .key(&format!("remote-device-rename-cancel-{}", device.id));
                        chrome::input_with_actions(input, [save_btn, cancel_btn])
                    } else {
                        let start_id = device.id.clone();
                        let start_name = device.name.clone();
                        let rename_btn = chrome::secondary_action(
                            rename_label,
                            !can_edit_device,
                            move |s: &mut S| {
                                if let Some(state) = access(s) {
                                    state.rename_draft =
                                        Some((start_id.clone(), TextEdit::new(&start_name)));
                                }
                            },
                        )
                        .label(&format!("{rename_label} · {}", device.name))
                        .key(&format!("remote-device-rename-{}", device.id));
                        let revoke_btn =
                            control(revoke, false, false, Action::Revoke(device.id.clone()))
                                .label(&format!("{revoke} · {} · {origin} · {detail}", device.name))
                                .key(&format!("remote-device-revoke-{}", device.id));
                        chrome::remote_device_actions([rename_btn, revoke_btn])
                    };
                    list = list.child(chrome::remote_device_card(
                        &device.name,
                        &origin,
                        approved.as_deref(),
                        &detail,
                        uncertain,
                        actions,
                    ));
                }
                devices_card = Some(chrome::card(list));
            }
        }
        if available {
            if let Some(err) = &self.error {
                rc = rc.child(rune_theme_codenomad::feedback::inline_error(err.as_str()));
            }
        } else if host_ready
            && (!prefs.can_retry()
                || prefs.transport_lost()
                || if is_local {
                    prefs.backend.as_ref()
                } else {
                    self.server.backend()
                }
                .is_some_and(|b| !super::ServerOwner::backend_verified(b)))
        {
            rc = rc.child(rune_theme_codenomad::feedback::inline_error(t(
                "rune.connect_error",
            )));
        }

        // REMOTE_CONTROL.md: Remote Control comes first; Direct/LAN access sits below in one
        // collapsed disclosure that opens automatically while the server listens beyond localhost.
        col()
            .full_width()
            .separate(Space::Md)
            .child(chrome::card(rc))
            .children(self.pairing.as_ref().filter(|_| available).map(|active| {
                chrome::card(pairing_view::view(
                    &active.pairing,
                    &self.copy,
                    busy,
                    shared,
                    access,
                ))
            }))
            .children(devices_card)
            .children(
                is_local
                    .then(|| approval::view(self, shared, approval_access, edit))
                    .flatten(),
            )
            .children(
                (is_local && available).then(|| self.direct.view(shared, available, access, edit)),
            )
    }
}

impl super::opencode::remote::ServerPicker for Remote {
    const KEY: &'static str = "remote-server";

    fn picker(&mut self) -> &mut super::opencode::remote::State {
        &mut self.server
    }

    fn choose(&mut self, prefs: &mut Preferences, target: super::opencode::remote::Target) {
        if self.flight.is_some() || self.starting.is_some() || !self.detached_mutations.is_empty() {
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
