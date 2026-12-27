//! Reply reconciliation for Settings -> Remote Access: what each answer to a request settles.
use super::{
    Action, ErrorText, FlightStamp, Mutation, MutationOutcome, Remote, Reply, SnapshotRead,
};
use crate::{backend::Backend, settings::Preferences};
use codenomad_client::settings::remote::{self, Device, Pairing, Status};
use rune::Waker;

const STATE_ERROR: &str = "remoteControl.state.error";

impl Remote {
    /// `false` when a dropped read leaves a queued refresh for the next poll.
    pub(super) fn apply_reply(
        &mut self,
        prefs: &Preferences,
        backend: Option<&Backend>,
        wake: &Waker,
        received: (FlightStamp, Reply),
    ) -> bool {
        let (stamp, reply) = received;
        let current = backend
            .filter(|b| self.matches_backend(prefs, b) && Self::stamp_matches(prefs, b, &stamp));
        match reply {
            Reply::Snapshot(Ok(read), revoke_err) => {
                return self.settle_snapshot(read, revoke_err, current.is_some());
            }
            Reply::Snapshot(Err(err), revoke_err) => {
                self.settle_failed_snapshot(err, revoke_err, current.is_some());
            }
            Reply::Started(Ok(started)) => self.settle_started(prefs, current, wake, started),
            Reply::Started(Err(err)) => {
                self.unconfirmed = Some(Mutation::Start);
                self.report_failed_write(err, Some(MutationOutcome::Start), current.is_some());
                self.read_after_failure(prefs, backend, wake);
            }
            Reply::Status(Ok(status)) => self.settle_status(status, current.is_some()),
            Reply::Status(Err(err)) => {
                let outcome = self.unconfirmed.as_ref().map(Mutation::outcome);
                self.report_failed_write(err, outcome, current.is_some());
                self.read_after_failure(prefs, backend, wake);
            }
            Reply::Pairing(Ok((pairing, direct))) => {
                self.settle_pairing(pairing, direct, current.is_some());
            }
            Reply::Pairing(Err(err)) => {
                self.report_failed_write(err, Some(MutationOutcome::Pair), current.is_some());
                self.read_after_failure(prefs, backend, wake);
            }
        }
        true
    }

    /// Nothing read so far can be acted on until a fresh read.
    pub(super) fn unverify(&mut self) {
        self.snapshot_verified = false;
        self.devices_verified = false;
        self.needs_read = true;
    }

    pub(super) fn count_error(&mut self) {
        self.consecutive_poll_errors = self.consecutive_poll_errors.saturating_add(1);
    }

    fn reject_reply(&mut self) {
        self.unverify();
        self.count_error();
        self.clear_pairing();
        self.error = Some(ErrorText::Key(STATE_ERROR));
    }

    fn trust_reply(&mut self) {
        self.consecutive_poll_errors = 0;
        self.needs_read = false;
        self.snapshot_verified = true;
        self.error = None;
    }

    fn held_devices(&self) -> Option<Vec<Device>> {
        self.snapshot
            .as_ref()
            .and_then(|(_, devices)| devices.clone())
    }

    /// `false` when the read is unverified or superseded, and therefore dropped.
    fn settle_snapshot(
        &mut self,
        read: SnapshotRead,
        revoke_err: Option<remote::Error>,
        current: bool,
    ) -> bool {
        if !read.verified || !current {
            self.start_pairing = None;
            self.reject_reply();
            return false;
        }
        self.consecutive_poll_errors = 0;
        self.record_write_error(revoke_err);
        let status = read.status;
        let devices = if !status.manageable {
            None
        } else if read.devices_error.is_some() {
            self.devices_verified.then(|| self.held_devices()).flatten()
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
        #[cfg(any(mobile, test))]
        if self.snapshot_verified
            && self.devices_verified
            && !self.pending_refresh
            && !self
                .detached_mutations
                .iter()
                .any(|sent| sent.1 == self.owner_server)
        {
            self.left_unconfirmed.remove(&self.owner_server);
        }
        if self.needs_read {
            self.report_unread_write(read.devices_error);
        } else {
            self.confirm_write(&status, devices.as_deref(), read.devices_error);
        }
        self.publish_snapshot(status, devices);
        self.show_started_pairing();
        true
    }

    fn settle_failed_snapshot(
        &mut self,
        err: remote::Error,
        revoke_err: Option<remote::Error>,
        current: bool,
    ) {
        self.start_pairing = None;
        self.unverify();
        self.count_error();
        if !current {
            self.unconfirmed = None;
            self.clear_pairing();
            self.error = Some(ErrorText::Key(STATE_ERROR));
            return;
        }
        self.record_write_error(revoke_err);
        let stored = self.mutation_error.as_ref().map(|(_, err)| err.clone());
        self.error = stored
            .filter(|err| matches!(err, ErrorText::Raw(_)))
            .or_else(|| Some(ErrorText::from_remote(err, STATE_ERROR)));
    }

    /// Keeps a refused revoke or rename with the write until a read settles it.
    fn record_write_error(&mut self, err: Option<remote::Error>) {
        let (Some(err), Some(mutation)) = (err, self.unconfirmed.as_mut()) else {
            return;
        };
        if let Mutation::Revoke(_, stored) | Mutation::Rename(_, _, stored) = mutation {
            let err_text = ErrorText::from_remote(err, STATE_ERROR);
            *stored = Some(err_text.clone());
            self.mutation_error = Some((mutation.outcome(), err_text));
        }
    }

    /// The device list needed to confirm the write is still missing.
    fn report_unread_write(&mut self, devices_error: Option<remote::Error>) {
        let stored = self
            .mutation_error
            .as_ref()
            .map(|(_, e)| e.clone())
            .or_else(|| match &self.unconfirmed {
                Some(Mutation::Revoke(_, err) | Mutation::Rename(_, _, err)) => err.clone(),
                _ => None,
            });
        self.error = stored
            .clone()
            .filter(|err| matches!(err, ErrorText::Raw(_)))
            .or_else(|| devices_error.map(|err| ErrorText::from_remote(err, STATE_ERROR)))
            .or(stored)
            .or(Some(ErrorText::Key(STATE_ERROR)));
    }

    /// Judges the pending write and any earlier error against a complete read.
    fn confirm_write(
        &mut self,
        status: &Status,
        devices: Option<&[Device]>,
        devices_error: Option<remote::Error>,
    ) {
        let devices_failed = devices_error.is_some();
        self.settle_unconfirmed(status, devices, devices_failed);
        self.drop_resolved_error(status, devices, devices_failed);
        self.explicit_refresh = false;
        let explicit_mutation = self
            .mutation_error
            .as_ref()
            .map(|(_, err)| err.clone())
            .filter(|err| matches!(err, ErrorText::Raw(_)));
        self.error = explicit_mutation
            .or_else(|| devices_error.map(|err| ErrorText::from_remote(err, STATE_ERROR)))
            .or_else(|| self.mutation_error.as_ref().map(|(_, err)| err.clone()));
    }

    fn settle_unconfirmed(
        &mut self,
        status: &Status,
        devices: Option<&[Device]>,
        devices_failed: bool,
    ) {
        let Some(mutation) = self.unconfirmed.take() else {
            return;
        };
        let outcome = mutation.outcome();
        if outcome.confirmed(status, devices, devices_failed) {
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
                Mutation::Revoke(_, Some(err)) | Mutation::Rename(_, _, Some(err)) => err,
                _ => ErrorText::Key(STATE_ERROR),
            };
            self.mutation_error = Some((outcome, err_text));
        }
    }

    /// A server's own message stays until the user asks for a refresh.
    fn drop_resolved_error(
        &mut self,
        status: &Status,
        devices: Option<&[Device]>,
        devices_failed: bool,
    ) {
        if let Some((outcome, err)) = &self.mutation_error
            && (self.explicit_refresh || !matches!(err, ErrorText::Raw(_)))
            && (outcome.confirmed(status, devices, devices_failed)
                || (self.explicit_refresh
                    && !devices_failed
                    && matches!(outcome, MutationOutcome::Rename(_, _))))
        {
            self.mutation_error = None;
        }
    }

    /// Shows the link of a completed Start once a read agrees with its receipt.
    fn show_started_pairing(&mut self) {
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

    /// `current` is the backend the Start still belongs to.
    fn settle_started(
        &mut self,
        prefs: &Preferences,
        current: Option<&Backend>,
        wake: &Waker,
        started: remote::StartResponse,
    ) {
        self.unconfirmed = None;
        self.mutation_error = None;
        let Some(backend) = current else {
            self.reject_reply();
            return;
        };
        self.consecutive_poll_errors = 0;
        // A Stop in another window may have invalidated the Start receipt.
        self.start_pairing = Some(started);
        self.start(prefs, backend, wake, Action::Refresh { explicit: false });
    }

    fn settle_status(&mut self, status: Status, current: bool) {
        let mutation = self.unconfirmed.take();
        self.mutation_error = None;
        if !current {
            self.reject_reply();
            return;
        }
        self.trust_reply();
        if matches!(mutation, Some(Mutation::Stop))
            && self.pairing.as_ref().is_some_and(|p| !p.direct)
        {
            self.clear_pairing();
        }
        let devices = if status.manageable {
            self.held_devices()
        } else {
            self.devices_verified = true;
            None
        };
        self.publish_snapshot(status, devices);
    }

    fn settle_pairing(&mut self, pairing: Pairing, direct: bool, current: bool) {
        self.unconfirmed = None;
        self.mutation_error = None;
        if !current {
            self.reject_reply();
            return;
        }
        self.trust_reply();
        self.set_pairing(pairing, direct);
    }

    fn report_failed_write(
        &mut self,
        err: remote::Error,
        outcome: Option<MutationOutcome>,
        current: bool,
    ) {
        self.count_error();
        let err_text = if current {
            ErrorText::from_remote(err, STATE_ERROR)
        } else {
            ErrorText::Key(STATE_ERROR)
        };
        if current && let Some(outcome) = outcome {
            self.mutation_error = Some((outcome, err_text.clone()));
        }
        self.error = Some(err_text);
    }

    /// Reads the real state after a failed write, or forgets the write if the backend is gone.
    fn read_after_failure(&mut self, prefs: &Preferences, backend: Option<&Backend>, wake: &Waker) {
        if let Some(backend) = backend.filter(|b| self.matches_backend(prefs, b)) {
            self.start(prefs, backend, wake, Action::Refresh { explicit: false });
        } else {
            self.unconfirmed = None;
            self.unverify();
            self.clear_pairing();
        }
    }
}
