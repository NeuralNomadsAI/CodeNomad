mod apply;
mod mutations;
#[cfg(test)]
mod tests;

use super::{PendingJob, Ui};
use crate::agent_api::FormOwner;

impl Ui {
    pub(super) fn form_owner_departed(&mut self, session: String) {
        let stamp = self.forms_lane.observation();
        let departures = &mut self.forms_lane.local_departures;
        if departures.len() < 512 || departures.contains_key(&session) {
            departures.insert(session.clone(), stamp);
        }
        self.external_form_ids.remove(&session);
        self.external_observations
            .retain(|(form, _), (sid, _, _)| !*form || sid != &session);
        self.forms
            .retain(|f| !matches!(&f.owner,FormOwner::OtherSession(sid) if sid==&session));
        self.external_requests_rev = self.external_requests_rev.wrapping_add(1).max(1);
        self.reconcile_form_owner = None;
        self.forms_lane.reconciling = false;
        self.forms_lane.trailing = true;
        self.reconcile_selected();
        self.sync_error();
    }

    pub(super) fn dispatch_forms_read(&mut self, generation: u64) {
        let started = codenomad_client::stream::pending_observation();
        let job = match self
            .forms_lane
            .reconciling
            .then_some(self.reconcile_form_owner.as_ref())
            .flatten()
        {
            Some((_, owner)) => PendingJob::ReconcileFormOwner(owner.clone(), generation),
            None => PendingJob::Read(generation),
        };
        match self.handle.forms.try_send(job) {
            Ok(()) => {
                self.forms_lane.reading = true;
                if generation == self.forms_lane.generation {
                    self.forms_lane.trailing = false;
                }
                self.forms_lane.started = started;
                self.forms_lane.hint_during_job = false;
            }
            Err(error) if error.is_full() => {
                self.forms_lane.trailing = true;
            }
            Err(_) => {}
        }
    }
    pub(super) fn reset_forms_followup(&mut self) {
        self.forms_followup_pending = false;
        self.forms_followup_attempts = 0;
        self.forms_followup_stalls = 0;
        self.forms_followup_seen_dirs.clear();
        self.forms_followup_at = None;
    }

    pub(super) fn dispatch_session_forms_read(&mut self, generation: u64) {
        let Some(tx) = &self.handle.session_forms else {
            return;
        };
        if self.session_forms_reading || self.forms_lane.busy || self.forms_mutation_reading {
            self.session_forms_trailing = true;
            return;
        }
        let started = codenomad_client::stream::pending_observation();
        match tx.try_send(generation) {
            Ok(()) => {
                self.session_forms_reading = true;
                if generation == self.forms_lane.generation {
                    self.session_forms_trailing = false;
                }
                self.session_forms_started = started;
                self.forms_lane.hint_during_job = false;
            }
            Err(error) if error.is_full() => {
                self.session_forms_trailing = true;
            }
            Err(_) => {}
        }
    }

    pub(crate) fn refresh_forms(&mut self) {
        if self.scope_missing {
            return;
        }
        self.reset_forms_followup();
        let generation = self.forms_lane.bump();
        self.attention.invalidate_kind(1);
        self.dispatch_session_forms_read(generation);
        self.queue_forms_read(generation);
    }

    pub(crate) fn refresh_external_requests(&mut self) {
        if !self.scope_missing {
            self.reset_forms_followup();
            self.queue_forms_read(self.forms_lane.generation);
        }
    }

    pub(crate) fn poll_forms_followup(&mut self, now: f64, tx: &mut rune::Tx) {
        self.stamp_question_arrival(now);
        const MAX_GLOBAL_FORMS_FOLLOWUPS: u16 = 256;
        const MAX_GLOBAL_FORMS_STALLS: u8 = 4;
        const PROGRESS_DELAY_SECS: f64 = 0.5;
        const STALL_BASE_DELAY_SECS: f64 = 2.0;
        const MAX_DELAY_SECS: f64 = 30.0;
        if self.scope_missing
            || !self.online
            || !self.forms_followup_pending
            || self.forms_followup_attempts >= MAX_GLOBAL_FORMS_FOLLOWUPS
            || self.forms_followup_stalls > MAX_GLOBAL_FORMS_STALLS
            || self.forms_lane.reading
            || self.forms_lane.busy
            || self.forms_mutation_reading
            || self.forms_lane.trailing
        {
            return;
        }
        let delay = if self.forms_followup_stalls == 0 {
            PROGRESS_DELAY_SECS
        } else {
            (STALL_BASE_DELAY_SECS
                * (1u32 << self.forms_followup_stalls.saturating_sub(1).min(4)) as f64)
                .min(MAX_DELAY_SECS)
        };
        let retry_at = *self.forms_followup_at.get_or_insert(now + delay);
        if now < retry_at {
            tx.wake_at(retry_at);
            return;
        }
        self.forms_followup_pending = false;
        self.forms_followup_at = None;
        self.forms_followup_attempts = self.forms_followup_attempts.saturating_add(1);
        self.dispatch_forms_read(self.forms_lane.generation);
    }

    pub(super) fn queue_forms_read(&mut self, generation: u64) {
        if self.forms_lane.reading || self.forms_lane.busy || self.forms_mutation_reading {
            self.forms_lane.trailing = true;
            return;
        }
        self.dispatch_forms_read(generation);
    }
}
