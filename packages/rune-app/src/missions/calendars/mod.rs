//! Programmed Missions ("calendars") state and async controller owned by `missions::Panel`.
//! Consumes `codenomad_client::missions::{calendars, launch, model}` for scheduled launch criteria,
//! pre-first-launch matching, and repeated-passage history.
mod coordinator;
mod cron_shortcut;
mod cron_shortcut_view;
mod editor;
mod editor_view;
pub(super) mod summary;
mod view;

use super::detail::CancelToken;
use crate::platform::{self, reads::Reads};
use codenomad_client::{
    Receiver, Sender, Wake,
    backend::Backend,
    bounded,
    history::Result,
    missions::{
        CalendarAction, CalendarOutcome, CalendarRule, CalendarSaveRequest, CalendarTrigger,
        CalendarView, LaunchCriterion,
    },
};
use editor::{CalendarEditor, unsupported_error_key};

pub(super) use coordinator::CoordinatorChoice;
pub(super) use editor::{NewCalendar, ScheduleDraft, SchedulePicker};
pub(super) use editor_view::schedule_view;
pub(crate) use view::{collapsed_detail, delete_confirmation, inline_detail};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OpKind {
    Read,
    Mutate,
}

struct Completion {
    kind: OpKind,
    serial: u64,
    outcome: Result<CalendarOutcome>,
}

pub(crate) struct Calendars {
    out: Sender<Completion>,
    incoming: Receiver<Completion>,
    serial: u64,
    active_read: Option<(u64, CancelToken)>,
    active_mutation: Option<(u64, Option<String>)>,
    owed_refresh: bool,
    pub(super) entries: Vec<CalendarView>,
    pub(super) loaded: bool,
    pub(super) failed: bool,
    pub(super) unavailable: bool,
    pub(super) feedback: Option<&'static str>,
    pub(super) delete_confirm: Option<String>,
    pub(super) editor: Option<CalendarEditor>,
    creation_refused: bool,
    auth_expired: Option<Backend>,
}

impl Default for Calendars {
    fn default() -> Self {
        let (out, incoming) = bounded(4);
        Self {
            out,
            incoming,
            serial: 0,
            active_read: None,
            active_mutation: None,
            owed_refresh: false,
            entries: Vec::new(),
            loaded: false,
            failed: false,
            unavailable: false,
            feedback: None,
            delete_confirm: None,
            editor: None,
            creation_refused: false,
            auth_expired: None,
        }
    }
}

impl Calendars {
    pub(crate) fn is_composing(&self) -> bool {
        self.editor
            .as_ref()
            .is_some_and(CalendarEditor::is_composing)
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        self.entries.len().saturating_mul(512)
    }

    pub(crate) fn busy_read(&self) -> bool {
        self.active_read.is_some()
    }

    pub(crate) fn busy_mutation(&self) -> bool {
        self.active_mutation.is_some()
    }

    pub(crate) fn take_auth_expired(&mut self) -> Option<Backend> {
        self.auth_expired.take()
    }

    pub(in crate::missions) fn has_incoming(&self) -> bool {
        !self.incoming.is_empty()
    }

    pub(super) fn take_creation_refusal(&mut self) -> bool {
        std::mem::take(&mut self.creation_refused)
    }

    pub(crate) fn owns_conversation(&self, session_id: &str) -> bool {
        self.entries
            .iter()
            .any(|calendar| calendar.coordinator_session_id() == Some(session_id))
    }

    pub(crate) fn pending_delete(&self) -> Option<(&str, &str)> {
        let id = self.delete_confirm.as_deref()?;
        let calendar = self.entries.iter().find(|entry| entry.id == id)?;
        Some((calendar.id.as_str(), calendar.title.as_str()))
    }

    pub(crate) fn cancel(&mut self) {
        self.cancel_reads();
        self.delete_confirm = None;
    }

    pub(crate) fn on_reconnect(&mut self) {
        // Retire in-flight reads without dismissing an open delete confirmation modal.
        self.cancel_reads();
    }

    pub(crate) fn mark_cancel_reads(&self) {
        if let Some((_, cancel)) = &self.active_read {
            cancel.mark_aborted();
        }
    }

    fn cancel_reads(&mut self) {
        if let Some((_, cancel)) = self.active_read.take() {
            cancel.cancel();
        }
        self.owed_refresh = false;
    }

    pub(crate) fn reset_for_rebind(&mut self) {
        self.cancel();
        self.active_mutation = None;
    }

    pub(crate) fn refresh(&mut self, backend: &Backend, reads: &Reads, wake: &Wake) {
        if self.active_mutation.is_some() || self.active_read.is_some() {
            self.owed_refresh = true;
            return;
        }
        self.start_read(backend, reads, wake);
    }

    pub(crate) fn retry_refresh(&mut self, backend: &Backend, reads: &Reads, wake: &Wake) {
        // Keep `failed` set until a fresh read succeeds so the retry control remains stable and disabled while retrying.
        self.refresh(backend, reads, wake);
    }

    fn start_read(&mut self, backend: &Backend, reads: &Reads, wake: &Wake) {
        self.serial = self.serial.wrapping_add(1);
        let serial = self.serial;
        let (cancel, signal) = CancelToken::new();
        self.active_read = Some((serial, cancel));
        let backend = backend.clone();
        let reads = reads.clone();
        let out = self.out.clone();
        let wake = wake.clone();
        platform::spawn(async move {
            let outcome = signal
                .with_background(&reads, backend.mission_calendars(None))
                .await;
            if let Some(outcome) = outcome
                && !signal.is_cancelled()
                && out
                    .send(Completion {
                        kind: OpKind::Read,
                        serial,
                        outcome,
                    })
                    .await
                    .is_ok()
            {
                wake();
            }
        });
    }

    /// Returns `(ui_changed, mutated_successfully)` so `Panel::poll` can also
    /// refresh one-time `summaries` when a calendar `PUT`/delete updates the
    /// prepared Mission line.
    pub(crate) fn poll(
        &mut self,
        visible: bool,
        backend: &Backend,
        reads: &Reads,
        wake: &Wake,
    ) -> (bool, bool, Option<(String, Option<String>)>) {
        let mut changed = false;
        let mut mutated = false;
        let mut created = None;
        while let Ok(done) = self.incoming.try_recv() {
            match done.kind {
                OpKind::Read => {
                    if self
                        .active_read
                        .as_ref()
                        .is_none_or(|(serial, _)| *serial != done.serial)
                    {
                        continue;
                    }
                    self.active_read = None;
                    changed = true;
                    let owed = std::mem::take(&mut self.owed_refresh);
                    self.apply_outcome(OpKind::Read, done.outcome, backend);
                    if owed
                        && visible
                        && self.active_mutation.is_none()
                        && self.auth_expired.is_none()
                    {
                        self.start_read(backend, reads, wake);
                    }
                }
                OpKind::Mutate => {
                    if self.active_mutation.as_ref().map(|(serial, _)| *serial) != Some(done.serial)
                    {
                        continue;
                    }
                    let new_id = self.active_mutation.take().and_then(|(_, id)| id);
                    self.creation_refused = new_id.is_some()
                        && matches!(
                            done.outcome,
                            Ok(CalendarOutcome::InvalidInput
                                | CalendarOutcome::Unsupported(_)
                                | CalendarOutcome::RouteUnavailable)
                        );
                    let outcome = match (new_id, done.outcome) {
                        (Some(id), Ok(CalendarOutcome::Ok(list))) => {
                            if let Some(view) = list.iter().find(|view| view.id == id) {
                                created = Some((id, view.current_mission_id().map(str::to_owned)));
                                Ok(CalendarOutcome::Ok(list))
                            } else {
                                Err("saved Mission calendar missing from acknowledgement".into())
                            }
                        }
                        (_, outcome) => outcome,
                    };
                    if let Some((_, cancel)) = self.active_read.take() {
                        cancel.cancel();
                    }
                    changed = true;
                    let owed = std::mem::take(&mut self.owed_refresh);
                    let needs_resync = matches!(
                        outcome,
                        Ok(CalendarOutcome::Missing | CalendarOutcome::Unavailable) | Err(_)
                    );
                    if matches!(outcome, Ok(CalendarOutcome::Ok(_))) {
                        mutated = true;
                    }
                    self.apply_outcome(OpKind::Mutate, outcome, backend);
                    if (owed || needs_resync) && visible && self.auth_expired.is_none() {
                        self.start_read(backend, reads, wake);
                    }
                }
            }
        }
        (changed, mutated, created)
    }

    fn apply_outcome(&mut self, kind: OpKind, outcome: Result<CalendarOutcome>, backend: &Backend) {
        match outcome {
            Ok(CalendarOutcome::Ok(list)) => {
                self.entries = list;
                self.loaded = true;
                self.failed = false;
                self.unavailable = false;
                if kind == OpKind::Mutate {
                    self.feedback = None;
                    self.editor = None;
                    self.delete_confirm = None;
                }
                if self
                    .editor
                    .as_ref()
                    .is_some_and(|ed| !self.entries.iter().any(|item| item.id == ed.calendar_id))
                {
                    self.editor = None;
                }
                if self
                    .delete_confirm
                    .as_deref()
                    .is_some_and(|id| !self.entries.iter().any(|item| item.id == id))
                {
                    self.delete_confirm = None;
                }
            }
            Ok(CalendarOutcome::AuthExpired) => {
                self.auth_expired = Some(backend.clone());
                self.delete_confirm = None;
                self.owed_refresh = false;
            }
            Ok(CalendarOutcome::Unavailable | CalendarOutcome::RouteUnavailable) => {
                self.unavailable = true;
                self.failed = false;
                if kind == OpKind::Mutate {
                    self.feedback = Some("missions.control.unavailable.title");
                }
            }
            Ok(CalendarOutcome::Unsupported(reason)) => {
                self.feedback = Some(unsupported_error_key(reason));
            }
            Ok(CalendarOutcome::InvalidInput) => {
                self.feedback = Some("missions.control.mutation.error");
            }
            Ok(CalendarOutcome::Missing) => {
                self.feedback = Some("missions.control.mutation.conflict");
                self.delete_confirm = None;
                self.editor = None;
            }
            Err(_) => {
                if kind == OpKind::Read {
                    if self.loaded {
                        self.failed = true;
                    } else {
                        // Older servers without `/missions/calendars` or transient initial errors
                        // keep the empty section hidden without permanently blocking later passive recovery.
                        self.unavailable = true;
                    }
                } else {
                    self.feedback = Some("missions.control.mutation.error");
                }
            }
        }
    }

    pub(crate) fn toggle_pause(&mut self, id: &str, backend: &Backend, wake: &Wake) {
        if self.busy_mutation() {
            return;
        }
        let Some(calendar) = self.entries.iter().find(|entry| entry.id == id) else {
            return;
        };
        let action = if calendar.paused {
            CalendarAction::Resume
        } else {
            CalendarAction::Pause
        };
        self.spawn_mutation(backend, wake, MutationOp::Control(id.to_owned(), action));
    }

    pub(crate) fn request_delete(&mut self, id: &str) {
        if !self.busy_mutation() && self.entries.iter().any(|entry| entry.id == id) {
            self.delete_confirm = Some(id.to_owned());
            self.feedback = None;
        }
    }

    pub(crate) fn confirm_delete(&mut self, accept: bool, backend: &Backend, wake: &Wake) {
        let Some(id) = self.delete_confirm.take() else {
            return;
        };
        if !accept || self.busy_mutation() {
            return;
        }
        self.spawn_mutation(backend, wake, MutationOp::Delete(id));
    }

    pub(crate) fn open_editor(&mut self, id: &str) {
        if self.busy_mutation() {
            return;
        }
        if let Some(view) = self.entries.iter().find(|entry| entry.id == id) {
            self.editor = Some(CalendarEditor::from_view(view));
            self.delete_confirm = None;
            self.feedback = None;
        }
    }

    pub(crate) fn close_editor(&mut self) {
        self.editor = None;
    }

    pub(crate) fn save_editor(&mut self, backend: &Backend, wake: &Wake) {
        if self.busy_mutation() {
            return;
        }
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        let id = editor.calendar_id.clone();
        let Ok(request) = editor.build_request() else {
            return;
        };
        if request.configuration.is_empty_patch() {
            self.close_editor();
            return;
        }
        self.spawn_mutation(backend, wake, MutationOp::Save(id, Box::new(request)));
    }

    pub(super) fn save_new(
        &mut self,
        id: String,
        request: CalendarSaveRequest,
        check_first: bool,
        backend: &Backend,
        wake: &Wake,
    ) {
        if !self.busy_mutation() {
            self.spawn_mutation(
                backend,
                wake,
                MutationOp::Create(id, Box::new(request), check_first),
            );
        }
    }

    fn spawn_mutation(&mut self, backend: &Backend, wake: &Wake, op: MutationOp) {
        // Cancel any in-flight GET so an older snapshot cannot overwrite this mutation's result.
        if let Some((_, cancel)) = self.active_read.take() {
            cancel.cancel();
        }
        self.owed_refresh = false;
        self.serial = self.serial.wrapping_add(1);
        let serial = self.serial;
        let new_id = match &op {
            MutationOp::Create(id, _, _) => Some(id.clone()),
            _ => None,
        };
        self.active_mutation = Some((serial, new_id));
        self.feedback = None;
        let backend = backend.clone();
        let out = self.out.clone();
        let wake = wake.clone();
        platform::spawn(async move {
            let outcome = match op {
                MutationOp::Control(id, action) => {
                    backend.control_mission_calendar(&id, action, None).await
                }
                MutationOp::Delete(id) => backend.delete_mission_calendar(&id, None).await,
                MutationOp::Create(id, request, check_first) => {
                    save_new_calendar(&backend, &id, &request, check_first).await
                }
                MutationOp::Save(id, request) => backend.save_mission_calendar(&id, &request).await,
            };
            if out
                .send(Completion {
                    kind: OpKind::Mutate,
                    serial,
                    outcome,
                })
                .await
                .is_ok()
            {
                wake();
            }
        });
    }

    #[cfg(test)]
    pub(crate) fn fixture_set_entries(&mut self, entries: Vec<CalendarView>) {
        self.entries = entries;
        self.loaded = true;
        self.failed = false;
        self.unavailable = false;
    }
}

enum MutationOp {
    Control(String, CalendarAction),
    Delete(String),
    Save(String, Box<CalendarSaveRequest>),
    Create(String, Box<CalendarSaveRequest>, bool),
}

fn matches_rule(criterion: &LaunchCriterion, rule: &CalendarRule) -> bool {
    match (criterion, &rule.trigger) {
        (LaunchCriterion::Cron { expression, zone }, CalendarTrigger::Cron { cron, tz }) => {
            cron.split_whitespace().eq(expression.split_whitespace())
                && tz.as_deref().unwrap_or(&rule.tz).eq_ignore_ascii_case(zone)
        }
        (LaunchCriterion::At { at, zone }, CalendarTrigger::At { at: saved, tz }) => {
            saved == at && tz.as_deref().unwrap_or(&rule.tz).eq_ignore_ascii_case(zone)
        }
        _ => false,
    }
}

async fn save_new_calendar(
    backend: &Backend,
    id: &str,
    request: &CalendarSaveRequest,
    check_first: bool,
) -> Result<CalendarOutcome> {
    let expected: Vec<_> = request
        .configuration
        .launch
        .iter()
        .flat_map(|launch| launch.when.iter())
        .filter(|item| {
            matches!(
                item,
                LaunchCriterion::Cron { .. } | LaunchCriterion::At { .. }
            )
        })
        .collect();
    let complete = |row: &CalendarView| {
        if row.current_mission_id().is_none() {
            return false;
        }
        if expected.is_empty() {
            return matches!(row.rules.as_slice(), [rule] if matches!(rule.trigger, CalendarTrigger::Every { .. }));
        }
        // Each submitted trigger needs a distinct rule, in any order.
        let mut unmatched = row.rules.iter().collect::<Vec<_>>();
        expected.len() == unmatched.len()
            && expected.iter().all(|criterion| {
                let Some(index) = unmatched
                    .iter()
                    .position(|rule| matches_rule(criterion, rule))
                else {
                    return false;
                };
                unmatched.swap_remove(index);
                true
            })
    };
    let recover = async |outcome, repair_partial| {
        let CalendarOutcome::Ok(list) = outcome else {
            return Ok(Some(outcome));
        };
        let Some(calendar) = list.iter().find(|calendar| calendar.id == id) else {
            return Ok(None);
        };
        let is_complete = complete(calendar);
        let paused = !is_complete || request.paused == Some(true);
        // A read with one active rule cannot prove an earlier Resume completed.
        let list = if paused != calendar.paused || (!paused && repair_partial) {
            let action = if paused {
                CalendarAction::Pause
            } else {
                CalendarAction::Resume
            };
            match backend
                .control_mission_calendar(id, action, request.directory.as_deref())
                .await?
            {
                CalendarOutcome::Ok(list)
                    if list.iter().any(|row| {
                        row.id == id && row.paused == paused && (!is_complete || complete(row))
                    }) =>
                {
                    list
                }
                _ => {
                    return Result::<Option<CalendarOutcome>>::Err(
                        "Mission calendar state unconfirmed".into(),
                    );
                }
            }
        } else {
            list
        };
        if is_complete {
            Ok(Some(CalendarOutcome::Ok(list)))
        } else if repair_partial {
            Ok(None)
        } else {
            Err("Mission calendar acknowledgement is incomplete".into())
        }
    };
    if check_first {
        let list = backend
            .mission_calendars(request.directory.as_deref())
            .await?;
        if let Some(outcome) = recover(list, true).await? {
            return Ok(outcome);
        }
    }
    let outcome = match backend.save_mission_calendar(id, request).await {
        Ok(list @ CalendarOutcome::Ok(_)) => match recover(list, false).await? {
            Some(settled) => return Ok(settled),
            None => Err("Mission calendar missing from acknowledgement".into()),
        },
        outcome => outcome,
    };
    if matches!(
        outcome,
        Ok(CalendarOutcome::Unavailable | CalendarOutcome::AuthExpired) | Err(_)
    ) && let Ok(list @ CalendarOutcome::Ok(_)) = backend
        .mission_calendars(request.directory.as_deref())
        .await
        && let Some(settled) = recover(list, false).await?
    {
        return Ok(settled);
    }
    outcome
}

#[cfg(test)]
mod tests;
