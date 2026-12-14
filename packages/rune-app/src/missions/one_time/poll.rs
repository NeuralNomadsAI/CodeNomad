use super::{
    Event, Mode, OneTimeController, PollEffect, ReadFieldError,
    wire::{create_error_key, delete_error_key, to_settings_template},
};
use crate::platform;
use codenomad_client::{
    Wake,
    backend::Backend,
    missions::{
        Cleanup, CreateMissionOutcome, CreationReceipt, DeleteMissionOutcome, DeleteMissionRequest,
        UpdateMissionOutcome, is_auth_expired, never_sent, request_id,
    },
    settings::missions::mission_defaults_for,
};
use rune::edit::TextEdit;

impl OneTimeController {
    pub(in crate::missions) fn submit(&mut self, backend: &Backend, wake: &Wake) {
        if self.busy {
            return;
        }
        self.error = None;
        self.status_note = None;
        match &mut self.mode {
            Some(Mode::Create(draft)) => {
                if draft.uncertain_request.is_some() {
                    return;
                }
                draft.validation_error = None;
                let request = match draft.build_request() {
                    Ok(req) => req,
                    Err(err_key) => {
                        draft.validation_error = Some(err_key);
                        return;
                    }
                };
                let automatic_play = self.lifecycle.clone().filter(|_| draft.start_on_creation);
                let req_id = request.request_id.clone();
                self.serial = self.serial.wrapping_add(1);
                let serial = self.serial;
                self.active_mutation = Some(serial);
                self.busy = true;
                self.status_note = Some("missions.control.mutation.pending");
                let backend = backend.clone();
                let out = self.out.clone();
                let wake = wake.clone();
                platform::spawn(async move {
                    let outcome = backend
                        .create_mission(&request)
                        .await
                        .unwrap_or(CreateMissionOutcome::Uncertain);
                    if let (Some(automatic_play), CreateMissionOutcome::Created(created)) =
                        (&automatic_play, &outcome)
                        && created.fresh
                    {
                        automatic_play.start(&backend, &wake, created).await;
                    }
                    let _ = out
                        .send(Event::CreateDone {
                            serial,
                            request_id: req_id,
                            outcome,
                        })
                        .await;
                    wake();
                });
            }
            Some(Mode::Edit(draft)) => {
                if draft.locked() {
                    return;
                }
                draft.form.validation_error = None;
                let request = match draft.build_request() {
                    Ok(req) => req,
                    Err(err_key) => {
                        draft.form.validation_error = Some(err_key);
                        if err_key == "missions.recurrence.profilesRequired" {
                            draft.form.profiles_open = true;
                            self.ensure_catalog(backend, wake);
                        }
                        return;
                    }
                };
                let mission_id = draft.mission_id.clone();
                self.serial = self.serial.wrapping_add(1);
                let serial = self.serial;
                self.active_mutation = Some(serial);
                self.busy = true;
                self.status_note = Some("missions.control.mutation.pending");
                let backend = backend.clone();
                let out = self.out.clone();
                let wake = wake.clone();
                platform::spawn(async move {
                    let outcome = backend
                        .update_mission(&mission_id, &request)
                        .await
                        .unwrap_or(UpdateMissionOutcome::Failed);
                    let _ = out.send(Event::UpdateDone { serial, outcome }).await;
                    wake();
                });
            }
            Some(Mode::Delete(draft)) => {
                draft.confirmed = true;
                draft.attempted = true;
                let mut request = DeleteMissionRequest {
                    request_id: draft.request_id.clone(),
                    expected_revision: draft.expected_revision,
                    delete_managed_sessions: draft.delete_managed_sessions,
                };
                let mission_id = draft.mission_id.clone();
                let already_sent = draft.sent_sessions;
                self.serial = self.serial.wrapping_add(1);
                let serial = self.serial;
                self.active_mutation = Some(serial);
                self.busy = true;
                self.status_note = Some("missions.control.mutation.pending");
                let backend = backend.clone();
                let out = self.out.clone();
                let wake = wake.clone();
                let lifecycle = self.lifecycle.clone();
                platform::spawn(async move {
                    // A new request reads `missionDeleteSessions` right before it (nothing is
                    // sent without it); a retry of the same request resends its value.
                    let sessions = match already_sent {
                        Some(sent) => Ok(sent),
                        None => backend
                            .read_mission_preferences_snapshot()
                            .await
                            .map(|prefs| prefs.delete_managed_sessions)
                            .map_err(|error| {
                                if is_auth_expired(&error) {
                                    DeleteMissionOutcome::AuthExpired
                                } else {
                                    DeleteMissionOutcome::Unconfirmed
                                }
                            }),
                    };
                    let (outcome, sent) = match sessions {
                        Ok(sessions) => {
                            request.delete_managed_sessions = sessions;
                            match backend.delete_mission(&mission_id, &request).await {
                                Ok(outcome) => (outcome, Some(sessions)),
                                // Never received: a retry reads the preference again.
                                Err(error) if never_sent(&error) => {
                                    (DeleteMissionOutcome::Unconfirmed, None)
                                }
                                Err(_) => (DeleteMissionOutcome::Unconfirmed, Some(sessions)),
                            }
                        }
                        Err(outcome) => (outcome, None),
                    };
                    if let Some(lifecycle) = lifecycle {
                        lifecycle
                            .deleted(&backend, &wake, &mission_id, &outcome)
                            .await;
                    }
                    let _ = out
                        .send(Event::DeleteDone {
                            serial,
                            mission_id,
                            request_id: request.request_id,
                            sent,
                            outcome,
                        })
                        .await;
                    wake();
                });
            }
            None => {}
        }
    }

    /// Resends a stale-revision refusal at the newer `revision` known once the directory settles.
    pub(in crate::missions) fn advance_delete(
        &mut self,
        backend: &Backend,
        wake: &Wake,
        directory_settled: bool,
        revision: impl Fn(&str) -> Option<(u64, String)>,
    ) {
        if self.busy {
            return;
        }
        let Some(Mode::Delete(draft)) = &mut self.mode else {
            return;
        };
        if !draft.confirmed {
            return;
        }
        if draft.awaiting_revision {
            if !directory_settled {
                return;
            }
            draft.awaiting_revision = false;
            match revision(&draft.mission_id) {
                Some(current) if current.0 > draft.expected_revision => {
                    // Renamed meanwhile: show the new name and wait for a confirmation.
                    if self.adopt_delete_revision(Some(current)) {
                        if let Some(Mode::Delete(draft)) = &mut self.mode {
                            draft.confirmed = false;
                        }
                        return;
                    }
                }
                // No newer revision known (or no row nor detail left): the server's refusal
                // stands, and confirming again retries; a Mission that is gone then reads as
                // deleted.
                _ => {
                    draft.confirmed = false;
                    self.error = Some(delete_error_key(DeleteMissionOutcome::RevisionConflict));
                    return;
                }
            }
        } else if draft.attempted {
            return;
        }
        self.submit(backend, wake);
    }

    pub(in crate::missions) fn reconcile_creation(&mut self, backend: &Backend, wake: &Wake) {
        if self.busy {
            return;
        }
        let Some(Mode::Create(draft)) = &self.mode else {
            return;
        };
        let Some(req_id) = draft.uncertain_request.clone() else {
            return;
        };
        let automatic_play = self.lifecycle.clone().filter(|_| draft.start_on_creation);
        self.error = None;
        self.serial = self.serial.wrapping_add(1);
        let serial = self.serial;
        self.active_mutation = Some(serial);
        self.busy = true;
        self.status_note = Some("missions.control.run.checking");
        let backend = backend.clone();
        let out = self.out.clone();
        let wake = wake.clone();
        platform::spawn(async move {
            let outcome = backend
                .mission_creation_receipt(&req_id)
                .await
                .unwrap_or(CreationReceipt::Unknown);
            // Unlike a replayed POST, the matching GET settles an uncertain
            // creation for which this draft has never dispatched Start.
            if let (Some(automatic_play), CreationReceipt::Created(created)) =
                (&automatic_play, &outcome)
            {
                automatic_play.start(&backend, &wake, created).await;
            }
            let _ = out.send(Event::ReceiptDone { serial, outcome }).await;
            wake();
        });
    }

    pub(in crate::missions) fn retry_cleanup(
        &mut self,
        backend: &Backend,
        cleanup: &Cleanup,
        wake: &Wake,
    ) {
        if self.busy {
            return;
        }
        let request = DeleteMissionRequest {
            request_id: cleanup.request_id.clone(),
            expected_revision: cleanup.expected_revision,
            delete_managed_sessions: cleanup.delete_managed_sessions,
        };
        if request.validate().is_err() {
            return;
        }
        let mission_id = cleanup.mission_id.clone();
        self.serial = self.serial.wrapping_add(1);
        let serial = self.serial;
        self.active_mutation = Some(serial);
        self.busy = true;
        self.error = None;
        self.status_note = Some("missions.cleanup.retrying");
        let backend = backend.clone();
        let out = self.out.clone();
        let wake = wake.clone();
        let lifecycle = self.lifecycle.clone();
        platform::spawn(async move {
            let outcome = backend
                .delete_mission(&mission_id, &request)
                .await
                .unwrap_or(DeleteMissionOutcome::Unconfirmed);
            if let Some(lifecycle) = lifecycle {
                lifecycle
                    .deleted(&backend, &wake, &mission_id, &outcome)
                    .await;
            }
            let _ = out.send(Event::CleanupRetryDone { serial, outcome }).await;
            wake();
        });
    }

    pub(in crate::missions) fn poll(&mut self, backend: &Backend) -> (bool, PollEffect) {
        let mut changed = false;
        if let Some(Mode::Create(draft)) = &mut self.mode
            && let Some(calendar) = draft.calendar.as_mut()
        {
            changed |= calendar.coordinator.poll();
        }
        let mut effect = PollEffect::None;
        while let Ok(ev) = self.incoming.try_recv() {
            match ev {
                Event::PrefsLoaded(signal, result) => {
                    if signal.is_cancelled() {
                        continue;
                    }
                    self.prefs_cancel = None;
                    self.prefs_loading = false;
                    changed = true;
                    if let Ok(prefs) = result {
                        self.prefs = prefs;
                        self.prefs_loaded = true;
                        match &mut self.mode {
                            Some(Mode::Create(d)) => {
                                if !d.profiles_custom && self.prefs.defaults_valid {
                                    d.profiles = mission_defaults_for(
                                        &self.prefs.defaults,
                                        to_settings_template(d.template),
                                        true,
                                    );
                                }
                            }
                            Some(Mode::Delete(d)) if !d.attempted => {
                                d.delete_managed_sessions = self.prefs.delete_managed_sessions;
                            }
                            _ => {}
                        }
                    }
                }
                Event::CatalogLoaded(signal, result) => {
                    if signal.is_cancelled() {
                        continue;
                    }
                    self.catalog_cancel = None;
                    self.catalog_loading = false;
                    match result {
                        Ok(catalog) => {
                            self.catalog = Some(catalog);
                            self.catalog_failed = false;
                        }
                        Err(()) => {
                            self.catalog_failed = true;
                        }
                    }
                    changed = true;
                }
                Event::EditBodiesLoaded {
                    read_serial,
                    mission_id,
                    result,
                } => {
                    if read_serial != self.read_serial {
                        continue;
                    }
                    self.read_cancel = None;
                    if let Some(Mode::Edit(draft)) = &mut self.mode
                        && draft.mission_id == mission_id
                    {
                        draft.loading_bodies = false;
                        draft.needs_reload = false;
                        match result {
                            Ok((objective, notes)) => {
                                if let Some(obj) = objective {
                                    draft.form.objective = TextEdit::new(&obj);
                                }
                                if let Some(n) = notes {
                                    draft.form.notes = TextEdit::new(&n);
                                    draft.initial_notes = n;
                                }
                                draft.bodies_ready = true;
                                draft.load_failed = false;
                                draft.load_changed = false;
                            }
                            Err(ReadFieldError::AuthExpired) => {
                                self.auth_expired = Some(backend.clone());
                                draft.bodies_ready = false;
                                draft.load_failed = true;
                                draft.load_changed = false;
                            }
                            Err(ReadFieldError::Changed) => {
                                draft.bodies_ready = false;
                                draft.load_failed = true;
                                draft.load_changed = true;
                            }
                            Err(ReadFieldError::Failed) => {
                                draft.bodies_ready = false;
                                draft.load_failed = true;
                                draft.load_changed = false;
                            }
                        }
                        changed = true;
                    }
                }
                Event::CreateDone {
                    serial,
                    request_id,
                    outcome,
                } => {
                    if self.active_mutation != Some(serial) {
                        continue;
                    }
                    self.active_mutation = None;
                    self.busy = false;
                    self.status_note = None;
                    changed = true;
                    match outcome {
                        CreateMissionOutcome::Created(created) => {
                            let parent_id = match self.mode.take() {
                                Some(Mode::Create(draft)) => draft.parent_id,
                                _ => None,
                            };
                            self.error = None;
                            effect = PollEffect::Created {
                                id: created.id,
                                parent_id,
                            };
                        }
                        CreateMissionOutcome::Rejected { code } => {
                            self.error = Some(create_error_key(code.as_deref()));
                        }
                        CreateMissionOutcome::AuthExpired => {
                            self.auth_expired = Some(backend.clone());
                            self.error = Some("missions.control.mutation.error");
                        }
                        CreateMissionOutcome::Uncertain => {
                            if let Some(Mode::Create(draft)) = &mut self.mode {
                                draft.uncertain_request = Some(request_id);
                            }
                            self.error = Some("missions.control.run.error");
                        }
                    }
                }
                Event::ReceiptDone { serial, outcome } => {
                    if self.active_mutation != Some(serial) {
                        continue;
                    }
                    self.active_mutation = None;
                    self.busy = false;
                    self.status_note = None;
                    changed = true;
                    match outcome {
                        CreationReceipt::Created(created) => {
                            let parent_id = match self.mode.take() {
                                Some(Mode::Create(draft)) => draft.parent_id,
                                _ => self
                                    .held_creation
                                    .as_deref()
                                    .and_then(|draft| draft.parent_id.clone()),
                            };
                            self.held_creation = None;
                            self.error = None;
                            effect = PollEffect::Created {
                                id: created.id,
                                parent_id,
                            };
                        }
                        CreationReceipt::Rejected => {
                            self.held_creation = None;
                            if let Some(Mode::Create(draft)) = &mut self.mode {
                                draft.uncertain_request = None;
                                draft.last_payload = None;
                                if let Ok(fresh) = request_id() {
                                    draft.request_id = fresh;
                                }
                            }
                            self.error = Some("missions.control.mutation.error");
                        }
                        CreationReceipt::AuthExpired => {
                            self.auth_expired = Some(backend.clone());
                        }
                        CreationReceipt::Unknown => {
                            self.error = Some("missions.control.run.error");
                        }
                    }
                }
                Event::UpdateDone { serial, outcome } => {
                    if self.active_mutation != Some(serial) {
                        continue;
                    }
                    self.active_mutation = None;
                    self.busy = false;
                    self.status_note = None;
                    changed = true;
                    match outcome {
                        UpdateMissionOutcome::Saved { .. } => {
                            self.mode = None;
                            self.error = None;
                            effect = PollEffect::Updated;
                        }
                        UpdateMissionOutcome::Conflict => {
                            if let Some(Mode::Edit(draft)) = &mut self.mode {
                                draft.conflict = true;
                            }
                            self.error = Some("missions.control.mutation.conflict");
                            effect = PollEffect::RefreshDirectory;
                        }
                        UpdateMissionOutcome::RequestConflict => {
                            self.error = Some("missions.control.mutation.requestConflict");
                        }
                        UpdateMissionOutcome::Forbidden => {
                            self.error = Some("missions.control.mutation.forbidden");
                        }
                        UpdateMissionOutcome::AuthExpired => {
                            self.auth_expired = Some(backend.clone());
                            self.error = Some("missions.control.mutation.error");
                        }
                        UpdateMissionOutcome::Failed => {
                            self.error = Some("missions.control.mutation.error");
                        }
                    }
                }
                Event::DeleteDone {
                    serial,
                    mission_id,
                    request_id: sent_request,
                    sent,
                    outcome,
                } => {
                    if self.active_mutation != Some(serial) {
                        continue;
                    }
                    self.active_mutation = None;
                    self.busy = false;
                    self.status_note = None;
                    changed = true;
                    let mut draft = match &mut self.mode {
                        Some(Mode::Delete(draft)) => Some(draft),
                        _ => None,
                    };
                    if let Some(draft) = draft.as_deref_mut()
                        && draft.request_id == sent_request
                        && sent.is_some()
                    {
                        draft.sent_sessions = sent;
                    }
                    if outcome == DeleteMissionOutcome::RetryPending
                        && let Some(d) = draft.as_ref()
                        && d.request_id == sent_request
                        && let Some(delete_managed_sessions) = sent
                    {
                        self.pending_deletes.insert(
                            mission_id.clone(),
                            DeleteMissionRequest {
                                request_id: sent_request,
                                expected_revision: d.expected_revision,
                                delete_managed_sessions,
                            },
                        );
                    } else if matches!(
                        outcome,
                        DeleteMissionOutcome::Deleted
                            | DeleteMissionOutcome::PendingCleanup
                            | DeleteMissionOutcome::Missing
                            | DeleteMissionOutcome::RevisionConflict
                    ) {
                        self.pending_deletes.remove(&mission_id);
                    }
                    match outcome {
                        // `Missing` is the server's `mission-not-found`: already gone.
                        DeleteMissionOutcome::Deleted
                        | DeleteMissionOutcome::PendingCleanup
                        | DeleteMissionOutcome::Missing => {
                            self.mode = None;
                            self.error = None;
                            effect = PollEffect::Deleted(mission_id);
                        }
                        // The Mission moved on since the row was read (a status tick): delete
                        // what the directory shows next, once.
                        DeleteMissionOutcome::RevisionConflict
                            if draft.as_ref().is_some_and(|d| !d.rebased) =>
                        {
                            if let Some(draft) = draft {
                                draft.awaiting_revision = true;
                                draft.rebased = true;
                            }
                            effect = PollEffect::RefreshDirectory;
                        }
                        other => {
                            // Reopen the confirmation with the reason.
                            if let Some(draft) = draft.as_deref_mut() {
                                draft.confirmed = false;
                            }
                            if other == DeleteMissionOutcome::AuthExpired {
                                self.auth_expired = Some(backend.clone());
                                self.error = Some("missions.cleanup.error.unconfirmed");
                            } else {
                                self.error = Some(delete_error_key(other));
                                effect = PollEffect::RefreshDirectory;
                            }
                        }
                    }
                }
                Event::CleanupRetryDone { serial, outcome } => {
                    if self.active_mutation != Some(serial) {
                        continue;
                    }
                    self.active_mutation = None;
                    self.busy = false;
                    self.status_note = None;
                    changed = true;
                    match outcome {
                        DeleteMissionOutcome::Deleted => {
                            self.error = None;
                            effect = PollEffect::RefreshDirectory;
                        }
                        DeleteMissionOutcome::AuthExpired => {
                            self.auth_expired = Some(backend.clone());
                        }
                        other => {
                            self.error = Some(delete_error_key(other));
                            effect = PollEffect::RefreshDirectory;
                        }
                    }
                }
            }
        }
        (changed, effect)
    }
}
