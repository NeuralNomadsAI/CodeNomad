//! State polling for Settings -> Remote Access.
use super::{Action, CONNECTING_POLL_DELAY, ErrorText, FlightStamp, Remote, Reply, recheck_timer};
use crate::{
    backend::Backend,
    settings::{Preferences, opencode::remote::ServersSupport},
};
use codenomad_client::TryRecvError;
use rune::Waker;

const APPROVAL_POLL_DELAY: std::time::Duration = std::time::Duration::from_secs(5);

/// The connection behind a client: any change makes what was read through it stale.
struct Link<'a> {
    server: Option<&'a str>,
    drop_gen: Option<u64>,
    stream_drop_epoch: Option<u64>,
    auth_gen: u64,
}

impl<'a> Link<'a> {
    fn of(prefs: &Preferences, backend: Option<&'a Backend>) -> Self {
        Self {
            server: backend.and_then(|b| b.client.server_identity()),
            drop_gen: backend.map(|b| b.client.drop_generation()),
            stream_drop_epoch: backend.map(|b| b.client.stream_drop_epoch()),
            auth_gen: prefs
                .authority_handle()
                .load(std::sync::atomic::Ordering::SeqCst),
        }
    }
}

impl Remote {
    /// Polls the Telegram, Discord and Slack cards of Settings -> Chat.
    pub(in crate::settings) fn poll_bridges(
        &mut self,
        prefs: &Preferences,
        servers_support: ServersSupport,
        wake: &Waker,
    ) -> bool {
        let synced = self.server.sync(prefs, servers_support, wake);
        // A control write left behind in Remote Access holds the server picker until it settles.
        let _ = self
            .starting
            .take_if(|start| !start.flight.2.is_empty() || start.flight.2.is_closed());
        let drained = self.drain_detached_mutations();
        let backend_owned = self.shown_backend(prefs).cloned();
        let backend = backend_owned.as_ref();
        let saved = !self.server.is_local();
        if saved {
            // These events come from this window's own server, not the selected one.
            prefs.take_telegram_dirty();
            prefs.take_discord_dirty();
            prefs.take_slack_dirty();
        }
        let mut changed = synced | drained;
        changed |= self.telegram.poll(prefs, backend, wake);
        changed |= self.discord.poll(prefs, backend, wake);
        changed |= self.slack.poll(prefs, backend, wake);

        // A saved server sends this window no events: recheck until the code is redeemed.
        let waiting = [
            self.telegram.awaits_pairing(),
            self.discord.awaits_pairing(),
            self.slack.awaits_pairing(),
        ];
        let Some(backend) = backend.filter(|_| saved && waiting.contains(&true)) else {
            self.bridge_recheck = None;
            return changed;
        };
        let Some((_, timer)) = &self.bridge_recheck else {
            self.bridge_recheck = Some(recheck_timer(CONNECTING_POLL_DELAY, wake));
            return changed;
        };
        if timer.try_recv().is_ok() {
            self.bridge_recheck = None;
            if waiting[0] {
                self.telegram.refresh(prefs, backend, wake);
            }
            if waiting[1] {
                self.discord.refresh(prefs, backend, wake);
            }
            if waiting[2] {
                self.slack.refresh(prefs, backend, wake);
            }
            changed = true;
        }
        changed
    }

    /// Polls the host controls of Settings -> Remote Access.
    pub(in crate::settings) fn poll_with_servers(
        &mut self,
        prefs: &Preferences,
        servers_support: ServersSupport,
        wake: &Waker,
    ) -> bool {
        let mut changed = self.server.sync(prefs, servers_support, wake);
        // A bridge write started on Settings -> Chat holds the server picker until drained.
        changed |= self.telegram.drain_detached_writes()
            | self.discord.drain_detached_writes()
            | self.slack.drain_detached_writes();
        let backend_owned = self.active_backend(prefs).cloned();
        let backend = backend_owned.as_ref();
        let link = Link::of(prefs, backend);
        if self.owner.as_deref() != backend.map(|b| b.client_id.as_str()) {
            self.change_owner(prefs, backend, &link, wake);
            return true;
        }
        if let Some(backend) = backend
            && self.link_changed(&link)
        {
            self.reconnect(prefs, backend, &link, wake);
            changed = true;
        }
        if self.drain_detached_mutations() {
            self.pending_refresh = true;
            changed = true;
        }
        changed |= self.start_pending_refresh(prefs, backend, wake);
        changed |= self.direct.poll(prefs, backend, wake);
        if !self.server.is_local() {
            changed |= self.poll_approval(prefs, backend, wake);
        }
        changed |= self.copy.poll();
        changed |= self.expire_pairing();
        changed |= self.recheck_when_due(prefs, backend, wake);
        let received = match self.take_reply(wake) {
            Ok(received) => received,
            Err(lost) => return changed || lost,
        };
        if self.apply_reply(prefs, backend, wake, received) {
            let usable = backend.filter(|b| self.matches_backend(prefs, b));
            self.start_pending_refresh(prefs, usable, wake);
        }
        self.sync_status_poll(wake);
        true
    }

    /// A saved server sends this window no events: its pairing requests are read on a timer.
    fn poll_approval(
        &mut self,
        prefs: &Preferences,
        backend: Option<&Backend>,
        wake: &Waker,
    ) -> bool {
        if self
            .approval_recheck
            .as_ref()
            .is_some_and(|(_, timer)| timer.try_recv().is_ok())
        {
            self.approval_recheck = None;
            self.approval.reread(wake);
        }
        let online = prefs.can_retry() && !prefs.transport_lost();
        let (changed, _) = self.approval.poll(backend, None, online, wake);
        if self.approval.available() && self.approval_recheck.is_none() {
            self.approval_recheck = Some(recheck_timer(APPROVAL_POLL_DELAY, wake));
        }
        changed
    }

    /// Drops everything read for the previous client and reads for the new one.
    fn change_owner(
        &mut self,
        prefs: &Preferences,
        backend: Option<&Backend>,
        link: &Link,
        wake: &Waker,
    ) {
        self.close();
        if let Some(start) = &self.starting
            && !backend.is_some_and(|b| Self::stamp_matches(prefs, b, &start.flight.0))
        {
            self.detach_active_mutation();
        }
        self.owner = backend.map(|b| b.client_id.clone());
        self.record_link(link);
        if let Some(backend) = backend {
            self.detached_mutations.retain(|(id, saved, _)| {
                *id == backend.client_id
                    || (link.server.is_some() && saved.as_deref() == link.server)
            });
            self.drain_detached_mutations();
            self.start(prefs, backend, wake, Action::Refresh { explicit: false });
            self.direct.poll(prefs, Some(backend), wake);
        }
    }

    fn link_changed(&self, link: &Link) -> bool {
        self.owner_drop_gen != link.drop_gen
            || self.owner_stream_drop_epoch != link.stream_drop_epoch
            || self.owner_server.as_deref() != link.server
            || self.owner_auth_gen != link.auth_gen
    }

    fn record_link(&mut self, link: &Link) {
        self.owner_server = link.server.map(str::to_owned);
        self.owner_drop_gen = link.drop_gen;
        self.owner_stream_drop_epoch = link.stream_drop_epoch;
        self.owner_auth_gen = link.auth_gen;
    }

    /// Same client over a new connection: keeps the card, but reads it again.
    fn reconnect(&mut self, prefs: &Preferences, backend: &Backend, link: &Link, wake: &Waker) {
        self.detach_active_mutation();
        self.flight = None;
        self.recheck = None;
        self.consecutive_poll_errors = 0;
        self.unverify();
        if let Some((_, devices)) = &mut self.snapshot {
            *devices = None;
        }
        self.clear_pairing();
        self.direct_origin_open = false;
        if self.owner_server.as_deref() != link.server {
            self.direct_origin = None;
        }
        self.record_link(link);
        self.direct.on_unverified();
        self.start(prefs, backend, wake, Action::Refresh { explicit: false });
        self.direct.refresh(prefs, backend, wake);
    }

    fn start_pending_refresh(
        &mut self,
        prefs: &Preferences,
        backend: Option<&Backend>,
        wake: &Waker,
    ) -> bool {
        if self.pending_refresh
            && self.flight.is_none()
            && let Some(backend) = backend
        {
            self.pending_refresh = false;
            self.start(prefs, backend, wake, Action::Refresh { explicit: false });
            return true;
        }
        false
    }

    fn expire_pairing(&mut self) -> bool {
        let expired = self
            .pairing
            .as_ref()
            .is_some_and(|active| active.pairing.remaining().is_zero());
        if expired {
            self.clear_pairing();
        }
        expired
    }

    /// The timer is left unread while the user is editing, so the read happens afterwards.
    fn recheck_when_due(
        &mut self,
        prefs: &Preferences,
        backend: Option<&Backend>,
        wake: &Waker,
    ) -> bool {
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
                return true;
            }
        }
        false
    }

    /// The finished request and its stamp. `Err` says whether losing one changed the card.
    fn take_reply(&mut self, wake: &Waker) -> Result<(FlightStamp, Reply), bool> {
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
        let Some((stamp, _, receiver)) = slot else {
            return Err(false);
        };
        let reply = match receiver.try_recv() {
            Ok(reply) => reply,
            Err(TryRecvError::Closed) => {
                self.flight = None;
                self.start_pairing = None;
                if is_start {
                    self.starting = None;
                }
                self.unverify();
                self.count_error();
                self.error = Some(ErrorText::Key("remoteControl.state.error"));
                self.sync_status_poll(wake);
                return Err(true);
            }
            Err(TryRecvError::Empty) => return Err(false),
        };
        let stamp = stamp.clone();
        if is_start {
            self.starting = None;
        } else {
            self.flight = None;
        }
        Ok((stamp, reply))
    }
}
