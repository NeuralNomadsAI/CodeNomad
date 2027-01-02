//! One-time Mission create, edit (`mission.configure`) and delete (`mission.delete`)
//! controller owned by `missions::Panel`.
mod drafts;
mod poll;
mod wire;
pub(super) use self::drafts::{
    CreateDraft, CreatePicker, DeleteDraft, EditDraft, Mode, PollEffect, ReadFieldError,
};
use self::wire::read_whole_field;
pub(super) use self::wire::{
    from_wire_exec, from_wire_profiles, read_brief_field, to_wire_profiles,
};
use super::{
    detail::{CancelSignal, CancelToken},
    lifecycle::LifecycleUpdates,
};
use crate::platform::{self, reads::Reads};
use codenomad_client::{
    Receiver, Sender, Wake,
    backend::Backend,
    bounded,
    missions::{
        CreateMissionOutcome, CreationReceipt, DeleteMissionOutcome, DeleteMissionRequest,
        ExecutionProfile, MissionPreferencesSnapshot, Template, UpdateMissionOutcome, request_id,
    },
    settings::missions::{MissionCatalog, read_mission_catalog},
};
use rune::edit::TextEdit;

enum Event {
    PrefsLoaded(CancelSignal, Result<MissionPreferencesSnapshot, ()>),
    CatalogLoaded(CancelSignal, Result<MissionCatalog, ()>),
    EditBodiesLoaded {
        read_serial: u64,
        mission_id: String,
        result: Result<(Option<String>, Option<String>), ReadFieldError>,
    },
    LiveCoordinatorLoaded {
        session_serial: u64,
        mission_id: String,
        result: Result<ExecutionProfile, ()>,
    },
    CreateDone {
        serial: u64,
        request_id: String,
        outcome: CreateMissionOutcome,
    },
    ReceiptDone {
        serial: u64,
        outcome: CreationReceipt,
    },
    UpdateDone {
        serial: u64,
        outcome: UpdateMissionOutcome,
    },
    DeleteDone {
        serial: u64,
        mission_id: String,
        request_id: String,
        /// `deleteManagedSessions` sent under `request_id`; `None` when nothing was sent.
        sent: Option<bool>,
        outcome: DeleteMissionOutcome,
    },
}

pub(super) struct OneTimeController {
    out: Sender<Event>,
    incoming: Receiver<Event>,
    serial: u64,
    read_serial: u64,
    session_serial: u64,
    pub(super) mode: Option<Mode>,
    held_creation: Option<Box<CreateDraft>>,
    pub(super) busy: bool,
    pub(super) error: Option<&'static str>,
    pub(super) status_note: Option<&'static str>,
    pub(super) lifecycle: Option<LifecycleUpdates>,
    pub(super) catalog: Option<MissionCatalog>,
    pub(super) catalog_loading: bool,
    pub(super) catalog_failed: bool,
    pub(super) prefs: MissionPreferencesSnapshot,
    pub(super) prefs_loaded: bool,
    pub(super) prefs_stale: bool,
    pub(super) prefs_loading: bool,
    last_synced_prefs: Option<MissionPreferencesSnapshot>,
    active_mutation: Option<u64>,
    pending_deletes: std::collections::HashMap<String, DeleteMissionRequest>,
    read_cancel: Option<CancelToken>,
    session_cancel: Option<CancelToken>,
    catalog_cancel: Option<CancelToken>,
    prefs_cancel: Option<CancelToken>,
    auth_expired: Option<Backend>,
}

impl Default for OneTimeController {
    fn default() -> Self {
        let (out, incoming) = bounded(16);
        Self {
            out,
            incoming,
            serial: 0,
            read_serial: 0,
            session_serial: 0,
            mode: None,
            held_creation: None,
            busy: false,
            error: None,
            status_note: None,
            lifecycle: None,
            catalog: None,
            catalog_loading: false,
            catalog_failed: false,
            prefs: MissionPreferencesSnapshot::default(),
            prefs_loaded: false,
            prefs_stale: false,
            prefs_loading: false,
            last_synced_prefs: None,
            active_mutation: None,
            pending_deletes: Default::default(),
            read_cancel: None,
            session_cancel: None,
            catalog_cancel: None,
            prefs_cancel: None,
            auth_expired: None,
        }
    }
}

impl OneTimeController {
    pub(super) fn create_draft_mut(&mut self) -> Option<&mut CreateDraft> {
        match self.mode.as_mut()? {
            Mode::Create(draft) => Some(draft),
            _ => None,
        }
    }

    pub(super) fn form_mut(&mut self) -> Option<&mut CreateDraft> {
        match self.mode.as_mut()? {
            Mode::Create(draft) => Some(draft),
            Mode::Edit(draft) if !draft.locked() => Some(&mut draft.form),
            _ => None,
        }
    }

    pub(super) fn is_composing(&self) -> bool {
        match &self.mode {
            Some(Mode::Create(d)) => d.is_composing(),
            Some(Mode::Edit(d)) => d.form.is_composing(),
            Some(Mode::Delete(_)) | None => false,
        }
    }

    /// The deletion awaiting confirmation: before its first send, and again after a failure.
    pub(in crate::missions) fn delete_dialog(&self) -> Option<&DeleteDraft> {
        match &self.mode {
            Some(Mode::Delete(draft)) if !draft.confirmed => Some(draft),
            _ => None,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.mode.is_some()
    }

    pub(super) fn take_auth_expired(&mut self) -> Option<Backend> {
        self.auth_expired.take()
    }

    pub(super) fn cancel_reads(&mut self) {
        if let Some(Mode::Create(draft)) = &mut self.mode
            && let Some(calendar) = draft.calendar.as_mut()
        {
            calendar.coordinator.cancel();
        }
        if let Some(cancel) = self.read_cancel.take() {
            cancel.cancel();
            self.read_serial = self.read_serial.wrapping_add(1);
            if let Some(Mode::Edit(draft)) = &mut self.mode
                && draft.loading_bodies
            {
                draft.loading_bodies = false;
                draft.needs_reload = true;
            }
        }
        if let Some(cancel) = self.session_cancel.take() {
            cancel.cancel();
            self.session_serial = self.session_serial.wrapping_add(1);
        }
        if let Some(cancel) = self.catalog_cancel.take() {
            cancel.cancel();
            self.catalog_loading = false;
        }
        if let Some(cancel) = self.prefs_cancel.take() {
            cancel.cancel();
            self.prefs_loading = false;
        }
    }

    pub(super) fn resume_reads(
        &mut self,
        backend: &Backend,
        reads: &Reads,
        wake: &Wake,
        project_hint: Option<&str>,
    ) {
        if self.mode.is_none() {
            return;
        }
        let needs_prefs = !self.prefs_loaded
            || (self.prefs_stale && matches!(self.mode, Some(Mode::Create(_) | Mode::Edit(_))));
        if needs_prefs && !self.prefs_loading {
            self.load_prefs(backend, reads, wake);
        }
        if !self.catalog_failed && self.form_mut().is_some_and(|draft| draft.profiles_open) {
            self.ensure_catalog(backend, wake);
        }
        let mut load_session = None;
        match &mut self.mode {
            Some(Mode::Create(_)) => {}
            Some(Mode::Edit(draft)) => {
                if draft.coordinator_dedicated
                    && !draft.live_coordinator_loaded
                    && self.session_cancel.is_none()
                    && !draft.coordinator.is_empty()
                {
                    load_session = Some((draft.mission_id.clone(), draft.coordinator.clone()));
                }
                if !draft.bodies_ready && !draft.loading_bodies && draft.needs_reload {
                    if draft.project_id.is_empty()
                        && let Some(hint) = project_hint
                        && !hint.is_empty()
                    {
                        draft.project_id = hint.to_owned();
                    }
                    if !draft.project_id.is_empty() {
                        draft.needs_reload = false;
                        draft.loading_bodies = true;
                        draft.load_failed = false;
                        let mid = draft.mission_id.clone();
                        let fetch_obj = draft.fetch_objective;
                        let fetch_notes = draft.fetch_notes;
                        let allow_nf = draft.notes_allow_not_found;
                        self.load_edit_bodies(
                            backend,
                            reads,
                            wake,
                            &mid,
                            fetch_obj,
                            fetch_notes,
                            allow_nf,
                        );
                    }
                }
            }
            Some(Mode::Delete(_)) | None => {}
        }
        if let Some((mid, sid)) = load_session {
            self.load_edit_coordinator(backend, wake, &mid, &sid);
        }
    }

    pub(super) fn sync_live_prefs(&mut self, prefs: &MissionPreferencesSnapshot) {
        if self.last_synced_prefs.as_ref() == Some(prefs) {
            return;
        }
        self.last_synced_prefs = Some(prefs.clone());
        self.prefs = prefs.clone();
        match &mut self.mode {
            Some(Mode::Create(d)) => d.sync_resolved(&self.prefs),
            Some(Mode::Edit(d)) => d.form.sync_resolved(&self.prefs),
            Some(Mode::Delete(d)) if !d.attempted => {
                d.delete_managed_sessions = self.prefs.delete_managed_sessions;
            }
            _ => {}
        }
    }

    pub(super) fn reset_for_rebind(&mut self) {
        self.cancel_reads();
        if let Some(calendar) = self
            .create_draft_mut()
            .and_then(|draft| draft.calendar.as_mut())
        {
            calendar.coordinator.invalidate();
        }
        self.catalog = None;
        self.catalog_failed = false;
        self.prefs = MissionPreferencesSnapshot::default();
        self.prefs_loaded = false;
        self.prefs_stale = false;
        self.prefs_loading = false;
        self.last_synced_prefs = None;
    }

    pub(super) fn close(&mut self) {
        if self.busy {
            return;
        }
        self.cancel_reads();
        if matches!(self.mode, Some(Mode::Create(_) | Mode::Edit(_))) {
            self.prefs_stale = true;
        }
        if let Some(Mode::Create(draft)) = self.mode.take()
            && (draft.uncertain_request.is_some()
                || draft
                    .calendar
                    .as_ref()
                    .is_some_and(|calendar| calendar.last_request.is_some()))
        {
            self.held_creation = Some(draft);
        }
        self.error = None;
        self.status_note = None;
    }

    pub(super) fn open_create(&mut self, backend: &Backend, reads: &Reads, wake: &Wake) {
        self.open_create_with_parent(backend, reads, wake, None);
    }

    pub(super) fn open_create_with_parent(
        &mut self,
        backend: &Backend,
        reads: &Reads,
        wake: &Wake,
        parent_id: Option<String>,
    ) {
        if self.busy || self.is_open() {
            return;
        }
        self.cancel_reads();
        self.status_note = None;
        if let Some(held) = self.held_creation.take() {
            let calendar = held.calendar.is_some();
            self.mode = Some(Mode::Create(held));
            self.error = Some(if calendar {
                "missions.scheduling.uncertain"
            } else {
                "missions.control.run.error"
            });
            return;
        }
        self.error = None;
        let mut draft = CreateDraft::new(&self.prefs);
        draft.parent_id = parent_id;
        self.mode = Some(Mode::Create(Box::new(draft)));
        if !self.prefs_loaded || self.prefs_stale {
            self.load_prefs(backend, reads, wake);
        }
    }

    pub(super) fn settle_calendar_creation(&mut self, id: &str) -> bool {
        let matches = |draft: &CreateDraft| {
            draft
                .calendar
                .as_ref()
                .is_some_and(|calendar| calendar.calendar_id == id)
        };
        if self.create_draft_mut().is_some_and(|draft| matches(draft)) {
            if let Some(calendar) = self
                .create_draft_mut()
                .and_then(|draft| draft.calendar.as_mut())
            {
                calendar.last_request = None;
            }
            self.close();
            return true;
        }
        if self.held_creation.as_deref().is_some_and(matches) {
            self.held_creation = None;
        }
        false
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn open_edit(
        &mut self,
        backend: &Backend,
        reads: &Reads,
        wake: &Wake,
        project_id: &str,
        mission_id: &str,
        title: &str,
        revision: u64,
        template: Template,
        fetch_objective: bool,
        fetch_notes: bool,
        notes_allow_not_found: bool,
    ) {
        if self.busy || self.is_open() {
            return;
        }
        self.cancel_reads();
        self.error = None;
        self.status_note = None;
        let needs_fetch = fetch_objective || fetch_notes;
        let missing_project = needs_fetch && project_id.is_empty();
        let loading_bodies = needs_fetch && !missing_project;
        let bodies_ready = !needs_fetch;
        let mut form = CreateDraft::new(&self.prefs);
        form.title = TextEdit::new(title);
        form.template = template;
        form.profiles = None;
        let draft = EditDraft {
            form,
            initial_title: title.to_owned(),
            initial_notes: String::new(),
            initial_template: template,
            initial_profiles: None,
            initial_choices: None,
            initial_unattended: false,
            coordinator_dedicated: false,
            coordinator_sync_pending: false,
            has_recorded_session: false,
            live_coordinator: None,
            live_coordinator_loaded: false,
            initial: None,
            coordinator: String::new(),
            project_id: project_id.to_owned(),
            mission_id: mission_id.to_owned(),
            expected_revision: revision,
            fetch_objective,
            fetch_notes,
            notes_allow_not_found,
            bodies_ready,
            loading_bodies,
            load_failed: missing_project,
            needs_reload: false,
            conflict: false,
        };
        self.mode = Some(Mode::Edit(Box::new(draft)));
        if !self.prefs_loaded || self.prefs_stale {
            self.load_prefs(backend, reads, wake);
        }
        if loading_bodies {
            self.load_edit_bodies(
                backend,
                reads,
                wake,
                mission_id,
                fetch_objective,
                fetch_notes,
                notes_allow_not_found,
            );
        }
    }

    pub(super) fn retry_edit_bodies(
        &mut self,
        backend: &Backend,
        reads: &Reads,
        wake: &Wake,
        project_hint: Option<&str>,
        revision_hint: Option<u64>,
    ) {
        if self.busy {
            return;
        }
        let Some(Mode::Edit(draft)) = &mut self.mode else {
            return;
        };
        if draft.loading_bodies {
            return;
        }
        if let Some(hint) = project_hint
            && !hint.is_empty()
        {
            draft.project_id = hint.to_owned();
        }
        if let Some(rev) = revision_hint
            && rev > draft.expected_revision
        {
            draft.expected_revision = rev;
            draft.form.last_payload = None;
            if let Ok(fresh) = request_id() {
                draft.form.request_id = fresh;
            }
        }
        if draft.project_id.is_empty() {
            draft.bodies_ready = false;
            draft.load_failed = true;
            return;
        }
        let mid = draft.mission_id.clone();
        let fetch_obj = true;
        let fetch_notes = true;
        let allow_nf = true;
        draft.fetch_objective = fetch_obj;
        draft.fetch_notes = fetch_notes;
        draft.notes_allow_not_found = allow_nf;
        draft.bodies_ready = false;
        draft.loading_bodies = true;
        draft.load_failed = false;
        draft.needs_reload = false;
        draft.conflict = false;
        self.error = None;
        self.load_edit_bodies(backend, reads, wake, &mid, fetch_obj, fetch_notes, allow_nf);
    }

    pub(super) fn open_delete(
        &mut self,
        backend: &Backend,
        reads: &Reads,
        wake: &Wake,
        mission_id: &str,
        title: &str,
        revision: u64,
    ) {
        if self.busy || self.is_open() {
            return;
        }
        self.cancel_reads();
        self.error = None;
        self.status_note = None;
        let pending = self.pending_deletes.get(mission_id);
        let draft = DeleteDraft {
            mission_id: mission_id.to_owned(),
            title: title.to_owned(),
            expected_revision: pending.map_or(revision, |r| r.expected_revision),
            delete_managed_sessions: pending.map_or(self.prefs.delete_managed_sessions, |r| {
                r.delete_managed_sessions
            }),
            request_id: pending
                .map(|r| r.request_id.clone())
                .unwrap_or_else(|| request_id().unwrap_or_else(|_| "req-delete".into())),
            attempted: pending.is_some(),
            confirmed: false,
            dont_ask_again: false,
            sent_sessions: pending.map(|r| r.delete_managed_sessions),
            awaiting_revision: false,
            rebased: false,
        };
        self.mode = Some(Mode::Delete(draft));
        if pending.is_none() && !self.prefs_loaded {
            self.load_prefs(backend, reads, wake);
        }
    }

    /// The Mission of the open deletion.
    pub(in crate::missions) fn deleting(&self) -> Option<&str> {
        match &self.mode {
            Some(Mode::Delete(draft)) => Some(&draft.mission_id),
            _ => None,
        }
    }

    /// A confirmation by the user: deletes the newest revision known, with its own automatic
    /// stale-revision resend. Returns `false` when that revision renamed the Mission: the
    /// dialog shows the new name and waits for another confirmation.
    pub(in crate::missions) fn reconfirm_delete(&mut self, current: Option<(u64, String)>) -> bool {
        let renamed = self.adopt_delete_revision(current);
        if let Some(Mode::Delete(draft)) = &mut self.mode {
            draft.rebased = false;
        }
        !renamed
    }

    /// Adopts a newer revision known for the pending deletion, with the title it shows;
    /// returns whether that title differs from the one shown.
    pub(in crate::missions) fn adopt_delete_revision(
        &mut self,
        current: Option<(u64, String)>,
    ) -> bool {
        if let Some(Mode::Delete(draft)) = &mut self.mode
            && let Some((current, title)) = current
            && current > draft.expected_revision
        {
            let renamed = draft.title != title;
            draft.title = title;
            // Only a definitive revision refusal releases a pending cleanup request.
            if self.pending_deletes.contains_key(&draft.mission_id) {
                return renamed;
            }
            draft.expected_revision = current;
            draft.request_id = request_id().unwrap_or_else(|_| "req-delete".into());
            draft.sent_sessions = None;
            draft.attempted = false;
            return renamed;
        }
        false
    }

    pub(super) fn ensure_catalog(&mut self, backend: &Backend, wake: &Wake) {
        if self.catalog.is_some() || self.catalog_loading {
            return;
        }
        self.catalog_loading = true;
        self.catalog_failed = false;
        let (cancel, signal) = CancelToken::new();
        self.catalog_cancel = Some(cancel);
        let backend = backend.clone();
        let out = self.out.clone();
        let wake = wake.clone();
        platform::spawn(async move {
            let ws = backend.workspace.clone();
            let result = signal
                .run(async {
                    read_mission_catalog(&backend, &ws, None, None)
                        .await
                        .map_err(|_| ())
                })
                .await;
            if let Some(result) = result
                && !signal.is_cancelled()
                && out.send(Event::CatalogLoaded(signal, result)).await.is_ok()
            {
                wake();
            }
        });
    }

    pub(super) fn load_prefs(&mut self, backend: &Backend, _reads: &Reads, wake: &Wake) {
        self.prefs_loading = true;
        let (cancel, signal) = CancelToken::new();
        self.prefs_cancel = Some(cancel);
        let backend = backend.clone();
        let out = self.out.clone();
        let wake = wake.clone();
        platform::spawn(async move {
            let result = signal
                .run(async {
                    backend
                        .read_mission_preferences_snapshot()
                        .await
                        .map_err(|_| ())
                })
                .await;
            if let Some(result) = result
                && !signal.is_cancelled()
                && out.send(Event::PrefsLoaded(signal, result)).await.is_ok()
            {
                wake();
            }
        });
    }

    pub(super) fn load_edit_coordinator(
        &mut self,
        backend: &Backend,
        wake: &Wake,
        mission_id: &str,
        session_id: &str,
    ) {
        if let Some(cancel) = self.session_cancel.take() {
            cancel.cancel();
        }
        let (cancel, signal) = CancelToken::new();
        self.session_cancel = Some(cancel);
        self.session_serial = self.session_serial.wrapping_add(1);
        let session_serial = self.session_serial;
        let backend = backend.clone();
        let out = self.out.clone();
        let wake = wake.clone();
        let mid = mission_id.to_owned();
        let sid = session_id.to_owned();
        platform::spawn(async move {
            let outcome = signal
                .run(async { backend.read_session_selection(&sid).await.map_err(|_| ()) })
                .await;
            if let Some(result) = outcome
                && !signal.is_cancelled()
                && out
                    .send(Event::LiveCoordinatorLoaded {
                        session_serial,
                        mission_id: mid,
                        result,
                    })
                    .await
                    .is_ok()
            {
                wake();
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn load_edit_bodies(
        &mut self,
        backend: &Backend,
        _reads: &Reads,
        wake: &Wake,
        mission_id: &str,
        fetch_objective: bool,
        fetch_notes: bool,
        notes_allow_not_found: bool,
    ) {
        let (cancel, signal) = CancelToken::new();
        self.read_cancel = Some(cancel);
        self.read_serial = self.read_serial.wrapping_add(1);
        let read_serial = self.read_serial;
        let backend = backend.clone();
        let out = self.out.clone();
        let wake = wake.clone();
        let mid = mission_id.to_owned();
        platform::spawn(async move {
            let outcome = signal
                .run(async {
                    let objective = if fetch_objective {
                        Some(read_whole_field(&backend, &mid, "objective", false).await?)
                    } else {
                        None
                    };
                    let notes = if fetch_notes {
                        Some(
                            read_whole_field(&backend, &mid, "notes", notes_allow_not_found)
                                .await?,
                        )
                    } else {
                        None
                    };
                    Ok((objective, notes))
                })
                .await;
            if let Some(result) = outcome
                && !signal.is_cancelled()
            {
                let _ = out
                    .send(Event::EditBodiesLoaded {
                        read_serial,
                        mission_id: mid,
                        result,
                    })
                    .await;
                wake();
            }
        });
    }
}

#[cfg(test)]
mod tests;
