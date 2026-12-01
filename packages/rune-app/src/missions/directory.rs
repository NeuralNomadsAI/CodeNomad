use super::{
    child_activity::{self, TaskFact},
    detail::{CancelToken, Detail, read_window},
    observation::{Observation, RowActivity},
    reader::Reader,
    task_seen::Acknowledgement,
};
use crate::platform::{self, reads::Reads};
use codenomad_client::{
    Receiver, Sender, Wake,
    backend::Backend,
    bounded,
    history::Result,
    missions::{
        ActorState, Cleanup, DirectoryChanged, DirectoryPage, DirectoryRows, RunState, Status,
        Summary, TaskMark, TaskStatus, Window,
    },
    runtime::timeout,
};
use rune::edit::TextEdit;
use rune_theme_codenomad::shell::notices::sidebar::SessionBadgeKind;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

const MAX_ROW_ACTIVITY_PROBES: usize = 8;
const MAX_CONCURRENT_ROW_ACTIVITY_PROBES: usize = 1;
const ROW_ACTIVITY_INTERVAL: f64 = 5.0;

#[derive(Default)]
struct RowObservation {
    display: RowActivity,
    flag_questions: Vec<codenomad_client::missions::MissionQuestion>,
    task_questions: Vec<codenomad_client::missions::MissionQuestion>,
    family_sessions: Option<HashSet<String>>,
    // Marks are captured at the summary revision; native activity changes independently.
    marks: Option<Arc<child_activity::Marks>>,
    detail_marks: Option<child_activity::Marks>,
    actors: Option<HashMap<String, ActorState>>,
    native: child_activity::native::Evidence,
    activity_attempted: bool,
    flag_attempted: bool,
    flag_observed: bool,
    flag_only: bool,
    marks_only: bool,
}

impl RowObservation {
    fn remove_settled_child_marks(
        &mut self,
        pending: impl Fn(&codenomad_client::missions::RequestIdentity) -> bool,
    ) {
        let questions = self.task_questions.iter().chain(&self.native.questions);
        let waiting: HashSet<_> = questions
            .clone()
            .filter(|q| pending(&q.request))
            .filter_map(|q| q.coordinator_child.as_deref())
            .collect();
        let settled: HashSet<_> = questions
            .filter(|q| !pending(&q.request))
            .filter_map(|q| q.coordinator_child.as_deref())
            .collect();
        self.native.states.retain(|key, state| {
            !matches!(state, ActorState::Form | ActorState::Permission)
                || self.native.links.get(key).is_none_or(|id| {
                    !settled.contains(id.as_str()) || waiting.contains(id.as_str())
                })
        });
    }
}

fn flag_probe_wanted(row: &Summary) -> bool {
    row.status == Status::Active
        && !matches!(
            row.run_state,
            Some(RunState::Prepared | RunState::Paused | RunState::Stopped)
        )
}

fn task_marks_wanted(row: &Summary, seen: Option<u64>) -> bool {
    row.task_count != Some(0)
        && (matches!(row.status, Status::Active | Status::Failed)
            || seen.is_some_and(|seen| row.updated_at > seen as f64))
}

fn row_probe_targets<'a>(
    rows: &'a [Summary],
    selected: Option<&'a str>,
    seen: &'a super::TaskSeen,
) -> impl Iterator<Item = (&'a Summary, bool, bool)> {
    let mut flags = 0;
    rows.iter().filter_map(move |row| {
        let selected = selected == Some(row.id.as_str());
        let flag = !selected && flag_probe_wanted(row) && flags < MAX_ROW_ACTIVITY_PROBES;
        flags += usize::from(flag);
        let marks = task_marks_wanted(row, seen.through(&row.id));
        (flag || marks).then_some((row, flag, marks))
    })
}
#[derive(Default)]
struct RowInvalidation {
    sessions: HashSet<String>,
    all: bool,
}

impl RowInvalidation {
    fn add(&mut self, session: Option<&str>) {
        if self.all {
            return;
        }
        if let Some(session) = session.filter(|_| self.sessions.len() < 32) {
            self.sessions.insert(session.into());
        } else {
            self.all = true;
            self.sessions.clear();
        }
    }

    fn affects(&self, observation: &RowObservation) -> bool {
        self.all
            || observation
                .family_sessions
                .as_ref()
                .is_none_or(|family| !family.is_disjoint(&self.sessions))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Summaries,
    Cleanups,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Read {
    Refresh,
    More,
}

#[derive(Default)]
struct Lane {
    active: Option<(u64, CancelToken)>,
    window: Option<Window>,
    failed: Option<Read>,
    owed: bool,
    seen: HashSet<(String, Option<String>)>,
}

struct Completion {
    kind: Kind,
    read: Read,
    serial: u64,
    page: Result<DirectoryPage>,
    #[cfg(not(test))]
    solid_seen: Option<super::task_seen::SolidSeen>,
}

pub(super) type StateCallback = std::rc::Rc<dyn Fn(&mut crate::State, &mut rune::Tx)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StagedPrimaryKind {
    Start,
    Resume,
    Pause,
    Check,
}

pub(super) struct StagedAction {
    pub glyph: &'static rune_theme_codenomad::missions::Glyph,
    pub label: &'static str,
    pub help: Option<&'static str>,
    pub disabled: bool,
    pub focusable_when_disabled: bool,
    pub primary_kind: Option<StagedPrimaryKind>,
    pub press: StateCallback,
}

#[derive(Default)]
pub(super) struct ToolbarStaging {
    pub primary: Option<StagedAction>,
    pub recovery: Option<StagedAction>,
    pub stop: Option<StagedAction>,
    pub interrupt: Option<StagedAction>,
    pub replay: Option<StagedAction>,
    pub request_update: Option<StagedAction>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct SelectedTask {
    pub mission_id: String,
    pub task_id: String,
    pub task_key: String,
}

pub(crate) struct Panel {
    pub(super) backend: Backend,
    pub(super) reads: Reads,
    pub(super) wake: Wake,
    out: Sender<Completion>,
    incoming: Receiver<Completion>,
    project: Option<String>,
    serial: u64,
    visible: bool,
    refresh_due: Option<f64>,
    last_passive: Option<f64>,
    now: f64,
    pub(super) scope: std::rc::Rc<()>,
    supported: Option<bool>,
    capability: Option<(CancelToken, Receiver<Option<bool>>)>,
    probe_attempted: bool,
    lanes: [Lane; 2],
    pub(super) summaries: Vec<Summary>,
    pub(super) cleanups: Vec<Cleanup>,
    pub(super) filter: TextEdit,
    pub(crate) selected: Option<String>,
    pub(super) selected_task: Option<SelectedTask>,
    selected_task_lookup_failed: Option<(String, String)>,
    navigation_epoch: u64,
    pub(super) detail: Detail,
    pub(super) control_fields: super::control_fields::Fields,
    pub(super) observation: Observation,
    pub(super) reader: Reader,
    pub(super) calendars: super::calendars::Calendars,
    pub(super) one_time: super::one_time::OneTimeController,
    pub(super) briefs: super::briefs::Briefs,
    pub(super) expanded_missions: HashSet<String>,
    pub(super) seen_completed: HashSet<String>,
    seen_initialized: bool,
    pub(super) task_seen: super::TaskSeen,
    task_seen_changes: Vec<Acknowledgement>,
    #[cfg(not(test))]
    solid_task_seen_scope: Option<String>,
    cached_session_activity: HashMap<String, ActorState>,
    row_activity_out: Sender<(String, u64, u64, Result<RowObservation>)>,
    row_activity_in: Receiver<(String, u64, u64, Result<RowObservation>)>,
    row_activity_epoch: u64,
    row_activity_due: Option<f64>,
    row_activity_settled: Option<f64>,
    row_activity_dirty: HashMap<String, RowInvalidation>,
    row_activity_deferred: HashMap<String, u64>,
    row_flag_deferred: HashMap<String, u64>,
    row_activities: HashMap<String, (u64, u64, RowObservation)>,
    row_activity_flights: HashMap<String, (u64, CancelToken)>,
    row_chevron_flights: HashMap<String, (u64, CancelToken)>,
    row_chevron_slot: Arc<async_lock::Semaphore>,
    reader_suspended: bool,
    pub(super) overflow_menu_open: bool,
    pub(super) toolbar_staging: std::cell::RefCell<ToolbarStaging>,
}

const KINDS: [Kind; 2] = [Kind::Summaries, Kind::Cleanups];

impl Panel {
    pub(super) fn question_task_links(
        &self,
        mission: &str,
        revision: u64,
    ) -> Option<&HashMap<String, String>> {
        let (seen_revision, _, row) = self.row_activities.get(mission)?;
        (*seen_revision == revision).then_some(&row.native.links)
    }

    pub(super) fn cached_task_questions(
        &self,
        mission: &str,
        revision: u64,
    ) -> impl Iterator<Item = &codenomad_client::missions::MissionQuestion> {
        self.row_activities
            .get(mission)
            .filter(move |(seen, epoch, _)| {
                *seen == revision
                    && *epoch == self.row_activity_epoch
                    && !self.row_activity_dirty.contains_key(mission)
            })
            .into_iter()
            .flat_map(|(_, _, row)| row.task_questions.iter().chain(&row.native.questions))
    }

    pub(super) fn closed_row_questions(
        &self,
        mission: &str,
    ) -> impl Iterator<Item = &codenomad_client::missions::RequestIdentity> {
        self.row_activities
            .get(mission)
            .filter(move |(revision, epoch, _)| {
                *epoch == self.row_activity_epoch
                    && self
                        .summaries
                        .iter()
                        .any(|row| row.id == mission && row.revision == *revision)
                    && !self.row_activity_dirty.contains_key(mission)
            })
            .into_iter()
            .flat_map(|(_, _, row)| &row.flag_questions)
            .map(|q| &q.request)
            .filter(|request| self.observation.request_pending(request))
    }

    pub(super) fn closed_row_question(
        &self,
        mission: &str,
    ) -> Option<codenomad_client::missions::RequestIdentity> {
        self.closed_row_questions(mission).next().cloned()
    }

    pub(crate) fn settle_question(
        &mut self,
        request: &codenomad_client::missions::RequestIdentity,
    ) {
        self.observation.settle_request(request);
        for (_, _, row) in self.row_activities.values_mut() {
            row.remove_settled_child_marks(|request| self.observation.request_pending(request));
        }
    }

    pub(crate) fn is_composing(&self) -> bool {
        self.filter.is_composing() || self.calendars.is_composing() || self.one_time.is_composing()
    }

    pub(crate) fn new(backend: Backend, project: Option<String>, reads: Reads, wake: Wake) -> Self {
        let (out, incoming) = bounded(4);
        let (row_activity_out, row_activity_in) = bounded(16);
        Self {
            backend,
            project,
            reads,
            wake,
            out,
            incoming,
            serial: 0,
            visible: false,
            refresh_due: None,
            last_passive: None,
            now: 0.0,
            scope: std::rc::Rc::new(()),
            supported: None,
            capability: None,
            probe_attempted: false,
            lanes: Default::default(),
            summaries: vec![],
            cleanups: vec![],
            filter: TextEdit::new(""),
            selected: None,
            selected_task: None,
            selected_task_lookup_failed: None,
            navigation_epoch: 0,
            detail: Detail::default(),
            control_fields: Default::default(),
            observation: Observation::default(),
            reader: Reader::default(),
            calendars: super::calendars::Calendars::default(),
            one_time: super::one_time::OneTimeController::default(),
            briefs: Default::default(),
            expanded_missions: HashSet::new(),
            seen_completed: HashSet::new(),
            seen_initialized: false,
            task_seen: super::TaskSeen::default(),
            task_seen_changes: Vec::new(),
            #[cfg(not(test))]
            solid_task_seen_scope: None,
            cached_session_activity: HashMap::new(),
            row_activity_out,
            row_activity_in,
            row_activity_epoch: 1,
            row_activity_due: None,
            row_activity_settled: None,
            row_activity_dirty: HashMap::new(),
            row_activity_deferred: HashMap::new(),
            row_flag_deferred: HashMap::new(),
            row_activities: HashMap::new(),
            row_activity_flights: HashMap::new(),
            row_chevron_flights: HashMap::new(),
            row_chevron_slot: Arc::new(async_lock::Semaphore::new(1)),
            reader_suspended: false,
            overflow_menu_open: false,
            toolbar_staging: std::cell::RefCell::new(ToolbarStaging::default()),
        }
    }

    pub(super) fn wake(&self) {
        (self.wake)();
    }

    pub(crate) fn same_workspace(&self, backend: &Backend) -> bool {
        self.backend.base == backend.base && self.backend.workspace == backend.workspace
    }

    pub(crate) fn navigation_epoch(&self) -> (u64, u64) {
        (self.navigation_epoch, self.reader.navigation_epoch())
    }

    /// Re-verifies that `session_id` is still the exact destination of the active task or mission
    /// before completing an asynchronous Open conversation switch.
    pub(crate) fn matches_active_conversation_target(&self, session_id: &str) -> bool {
        let active_task = match self.reader.target() {
            Some(super::reader::ReaderTarget::Task {
                mission_id,
                task_id,
                task_key,
            }) => Some((mission_id.as_str(), task_id.as_str(), task_key.as_str())),
            _ => self.selected_task.as_ref().map(|st| {
                (
                    st.mission_id.as_str(),
                    st.task_id.as_str(),
                    st.task_key.as_str(),
                )
            }),
        };
        if let Some((mission_id, task_id, task_key)) = active_task {
            let Some(snap) = self
                .detail
                .snapshot
                .as_ref()
                .filter(|s| s.header.root.id == mission_id)
            else {
                return false;
            };
            let Some(task) = snap.tasks.find_by_id_or_key(task_id, task_key) else {
                return false;
            };
            let actors = self.observation.current_actors();
            return super::task_rows::task_conversation_with_actors(
                snap.header.root.coordinator_session_id(),
                &actors,
                task,
            )
            .as_deref()
                == Some(session_id);
        }
        self.owns_conversation_target(session_id)
    }

    fn mark_panel_flights(&self, include_detail: bool, include_control: bool, include_probe: bool) {
        if include_detail {
            self.detail.mark_cancel();
            self.observation.mark_cancel();
        }
        if include_control {
            self.control_fields.mark_cancel();
        }
        for (_, cancel) in self
            .row_activity_flights
            .values()
            .chain(self.row_chevron_flights.values())
        {
            cancel.mark_aborted();
        }
        self.calendars.mark_cancel_reads();
        for lane in &self.lanes {
            if let Some((_, cancel)) = &lane.active {
                cancel.mark_aborted();
            }
        }
        if include_probe && let Some((cancel, _)) = &self.capability {
            cancel.mark_aborted();
        }
    }

    /// Rebinds the authenticated HTTP client after sign-in while preserving the selected Mission
    /// and any open Mission reader so the user returns to their reading state and revalidates it.
    pub(crate) fn rebind(&mut self, backend: Backend) {
        self.backend = backend;
        self.mark_panel_flights(true, true, true);
        self.cancel_probe();
        for lane in &mut self.lanes {
            if let Some((_, cancel)) = lane.active.take() {
                cancel.cancel();
            }
            lane.owed = false;
        }
        self.control_fields.cancel();
        self.observation.cancel();
        self.cancel_row_activities();
        self.detail.cancel();
        self.detail.clear_lookup_cache();
        self.reader.invalidate();
        self.calendars.reset_for_rebind();
        self.one_time.reset_for_rebind();
        self.briefs.close();
        if self.visible || self.reader.is_open() {
            self.refresh();
        }
        (self.wake)();
    }

    pub(crate) fn has_reader(&self) -> bool {
        self.reader.is_open()
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        self.evictable_inactive_bytes()
            .saturating_add(self.summaries.len().saturating_mul(256))
            .saturating_add(self.cleanups.len().saturating_mul(128))
            .saturating_add(self.calendars.retained_bytes())
    }

    pub(crate) fn evictable_inactive_bytes(&self) -> usize {
        self.reader
            .retained_bytes()
            .saturating_add(self.detail.retained_bytes())
    }

    pub(crate) fn evict_inactive_caches(&mut self) -> usize {
        self.reader
            .evict_cache()
            .saturating_add(self.detail.evict_snapshot())
    }

    pub(crate) fn evict_closed_reader_cache(&mut self) -> usize {
        if self.reader.is_open() {
            0
        } else {
            self.reader.evict_cache()
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture_cache_body(&mut self, mission_id: &str, text: String) {
        self.reader.fixture_cache_body(mission_id, text);
    }

    #[cfg(test)]
    pub(crate) fn fixture_add_summaries(&mut self, count: usize) {
        for index in 0..count {
            self.summaries.push(Summary {
                id: format!("mission-{index}"),
                title: Some(format!("Mission {index}")),
                objective: "Fixture".into(),
                status: codenomad_client::missions::Status::Active,
                run_state: None,
                coordinator_session_id: "ses_fixture".into(),
                actor_count: 1,
                updated_at: 0.0,
                revision: 0,
                finish_sequence: None,
                task_count: None,
            });
        }
    }

    pub(crate) fn close_reader(&mut self) -> Option<String> {
        self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
        let back = self.reader.take_return_focus();
        self.reader.close();
        self.detail.cancel_lookup();
        self.reader_suspended = false;
        if !self.visible {
            self.refresh_due = None;
            self.detail.cancel();
            self.observation.cancel();
        }
        back
    }

    pub(crate) fn suspend(&mut self) {
        self.reader_suspended = self.reader.is_open();
        self.mark_panel_flights(true, true, true);
        self.show(false);
        self.refresh_due = None;
        self.detail.cancel();
        self.observation.cancel();
        self.reader.suspend();
        self.calendars.cancel();
        self.one_time.cancel_reads();
        self.cancel_probe();
    }

    pub(crate) fn take_reader_auth_expired(&mut self) -> Option<Backend> {
        self.reader
            .take_auth_expired()
            .or_else(|| self.detail.take_auth_expired())
            .or_else(|| self.calendars.take_auth_expired())
            .or_else(|| self.one_time.take_auth_expired())
    }

    #[cfg(test)]
    pub(super) fn fixture_set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    #[cfg(test)]
    pub(crate) fn fixture_ready_with_lookup(
        &mut self,
        header: codenomad_client::missions::MapHeader,
        task_id: &str,
        task_key: &str,
    ) {
        self.supported = Some(true);
        self.probe_attempted = true;
        self.visible = true;
        self.project = Some(header.root.project_id().to_owned());
        self.selected = Some(header.root.id.clone());
        self.detail
            .fixture_snapshot_and_lookup(header, task_id.to_owned(), task_key.to_owned());
    }

    pub(crate) fn take_reader_copy(&mut self) -> Option<String> {
        self.reader.take_ready_copy()
    }

    pub(crate) fn take_reader_focus_close(&mut self) -> bool {
        self.reader.take_focus_close()
    }

    pub(super) fn toggle_overview(&mut self, id: &str) -> bool {
        self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
        if self.reader.is_overview_open(id) {
            self.reader.close();
            self.detail.cancel_lookup();
            false
        } else {
            if self.selected.as_deref() != Some(id) {
                self.select(id);
            }
            self.reader.open_overview(id.to_owned());
            (self.wake)();
            true
        }
    }

    pub(super) fn toggle_task(&mut self, mission_id: &str, task_id: &str, task_key: &str) -> bool {
        self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
        if self.reader.is_task_open(mission_id, task_id) {
            self.reader.close();
            self.detail.cancel_lookup();
            false
        } else {
            if self.selected.as_deref() != Some(mission_id) {
                self.select(mission_id);
            }
            self.selected_task_lookup_failed = None;
            self.selected_task = Some(SelectedTask {
                mission_id: mission_id.to_owned(),
                task_id: task_id.to_owned(),
                task_key: task_key.to_owned(),
            });
            self.acknowledge_task(mission_id, task_id, task_key);
            self.reader.open_task(
                mission_id.to_owned(),
                task_id.to_owned(),
                task_key.to_owned(),
            );
            (self.wake)();
            true
        }
    }

    pub(crate) fn show(&mut self, show: bool) {
        if self.visible == show {
            return;
        }
        self.visible = show;
        if show {
            self.selected_task_lookup_failed = None;
            self.refresh();
            self.one_time.resume_reads(
                &self.backend,
                &self.reads,
                &self.wake,
                self.project.as_deref(),
            );
        } else {
            self.overflow_menu_open = false;
            let keep_reader = self.reader.is_open();
            self.mark_panel_flights(!keep_reader, true, false);
            if !keep_reader {
                self.refresh_due = None;
                self.detail.cancel();
                self.observation.cancel();
            }
            self.control_fields.cancel();
            self.cancel_row_activities();
            self.calendars.cancel();
            self.one_time.cancel_reads();
            for lane in &mut self.lanes {
                if let Some((_, cancel)) = lane.active.take() {
                    cancel.cancel();
                }
                lane.owed = false;
            }
        }
    }

    pub(crate) fn refresh(&mut self) {
        self.selected_task_lookup_failed = None;
        if self.visible {
            self.detail.refresh();
            self.observation.refresh();
            self.row_activity_epoch = self.row_activity_epoch.wrapping_add(1).max(1);
            self.cancel_row_activities();
            self.row_activity_dirty.clear();
            self.row_activity_deferred.clear();
            self.row_flag_deferred.clear();
            if !self.summaries.is_empty() {
                self.row_activity_due = Some(self.now + 0.25);
            }
            self.calendars
                .refresh(&self.backend, &self.reads, &self.wake);
            for kind in KINDS {
                if self.busy(kind) {
                    self.lanes[kind as usize].owed = true;
                } else {
                    self.start(kind, Read::Refresh);
                }
            }
        } else if self.reader.is_open() {
            self.detail.refresh();
            self.observation.refresh();
        }
    }

    #[cfg(test)]
    pub(super) fn refresh_calendars(&mut self) {
        self.calendars
            .retry_refresh(&self.backend, &self.reads, &self.wake);
    }

    pub(super) fn toggle_calendar_pause(&mut self, id: &str) {
        self.overflow_menu_open = false;
        self.calendars.toggle_pause(id, &self.backend, &self.wake);
    }

    pub(super) fn request_calendar_delete(&mut self, id: &str) {
        self.overflow_menu_open = false;
        self.calendars.request_delete(id);
    }

    pub(super) fn open_calendar_editor(&mut self, id: &str) {
        self.overflow_menu_open = false;
        self.briefs.close();
        self.calendars.open_editor(id);
        if let Some(mission_id) = self
            .calendars
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .and_then(|entry| entry.current_mission_id())
            .map(str::to_owned)
        {
            self.expanded_missions.insert(mission_id);
        }
    }

    pub(super) fn save_calendar_editor(&mut self) {
        if self.briefs.mode.is_some() {
            return;
        }
        self.calendars.save_editor(&self.backend, &self.wake);
    }

    pub(crate) fn confirm_calendar_delete(&mut self, accept: bool) {
        self.calendars
            .confirm_delete(accept, &self.backend, &self.wake);
    }

    pub(super) fn open_create_mission(&mut self) {
        self.overflow_menu_open = false;
        self.briefs.close();
        self.one_time
            .open_create(&self.backend, &self.reads, &self.wake);
        (self.wake)();
    }

    pub(super) fn schedule_new_mission(&mut self) {
        if self.one_time.busy || self.calendars.unavailable {
            return;
        }
        let Some(draft) = self.one_time.create_draft_mut() else {
            return;
        };
        if draft.calendar.is_some() || draft.uncertain_request.is_some() {
            return;
        }
        if let Some(calendar) = super::calendars::NewCalendar::new() {
            self.calendars.feedback = None;
            draft.calendar = Some(Box::new(calendar));
            draft.profiles_open = true;
            draft.validation_error = None;
            self.ensure_one_time_catalog();
        } else {
            draft.validation_error = Some("missions.control.mutation.error");
        }
    }

    pub(super) fn calendar_criteria_mut(&mut self) -> Option<&mut super::calendars::ScheduleDraft> {
        if self.calendars.busy_mutation() {
            return None;
        }
        if let Some(draft) = self.one_time.create_draft_mut()
            && let Some(calendar) = draft.calendar.as_mut()
        {
            if calendar.last_request.is_some() {
                return None;
            }
            draft.validation_error = None;
            return Some(&mut calendar.schedule);
        }
        let editor = self.calendars.editor.as_mut()?;
        editor.validation_error = None;
        Some(&mut editor.schedule)
    }

    pub(super) fn coordinator_choice(
        &mut self,
    ) -> Option<&mut super::calendars::CoordinatorChoice> {
        if self.calendars.busy_mutation() {
            return None;
        }
        let calendar = self.one_time.create_draft_mut()?.calendar.as_mut()?;
        calendar
            .last_request
            .is_none()
            .then_some(&mut calendar.coordinator)
    }

    pub(super) fn load_calendar_coordinators(&mut self) {
        if !self.calendars.busy_mutation()
            && let Some(calendar) = self
                .one_time
                .create_draft_mut()
                .and_then(|d| d.calendar.as_mut())
        {
            calendar
                .coordinator
                .load(&self.backend, &self.reads, &self.wake);
        }
    }

    pub(super) fn open_edit_mission(&mut self, id: &str) {
        self.overflow_menu_open = false;
        let Some(summary) = self.summaries.iter().find(|row| row.id == id) else {
            return;
        };
        let mission_title = title(summary).to_owned();
        let revision = self
            .detail
            .snapshot
            .as_ref()
            .filter(|s| s.header.root.id == id)
            .map(|s| s.header.root.revision)
            .unwrap_or(summary.revision)
            .max(1);
        let snap_root = self
            .detail
            .snapshot
            .as_ref()
            .filter(|s| s.header.root.id == id)
            .map(|s| &s.header.root);
        let template = snap_root
            .map(|r| r.template())
            .unwrap_or(codenomad_client::missions::Template::Custom);
        let task_mode = snap_root
            .and_then(|r| r.task_mode())
            .unwrap_or(codenomad_client::missions::TaskMode::Native);
        let profiles = snap_root.and_then(|root| root.profiles());
        let fetch_obj = snap_root
            .and_then(|r| r.body("objective"))
            .is_none_or(|b| b.characters > 0);
        let notes_known_empty =
            snap_root.is_some_and(|r| r.body("notes").is_none_or(|b| b.characters == 0));
        let fetch_notes = !notes_known_empty;
        let notes_allow_not_found = snap_root.is_none();
        let project = self
            .project
            .clone()
            .or_else(|| snap_root.map(|r| r.project_id().to_owned()))
            .unwrap_or_default();
        self.briefs.close();
        self.one_time.open_edit(
            &self.backend,
            &self.reads,
            &self.wake,
            &project,
            id,
            &mission_title,
            revision,
            template,
            task_mode,
            fetch_obj,
            fetch_notes,
            notes_allow_not_found,
        );
        if let Some(super::one_time::Mode::Edit(draft)) = &mut self.one_time.mode
            && draft.mission_id == id
        {
            draft.profiles = profiles;
        }
        (self.wake)();
    }

    pub(super) fn reload_edit_mission(&mut self) {
        let mission_id = match &self.one_time.mode {
            Some(super::one_time::Mode::Edit(draft)) => draft.mission_id.clone(),
            _ => return,
        };
        let revision = self
            .detail
            .snapshot
            .as_ref()
            .filter(|s| s.header.root.id == mission_id)
            .map(|s| s.header.root.revision)
            .or_else(|| {
                self.summaries
                    .iter()
                    .find(|row| row.id == mission_id)
                    .map(|row| row.revision)
            });
        let project = self.project.as_deref().or_else(|| {
            self.detail
                .snapshot
                .as_ref()
                .filter(|s| s.header.root.id == mission_id)
                .map(|s| s.header.root.project_id())
        });
        self.one_time
            .retry_edit_bodies(&self.backend, &self.reads, &self.wake, project, revision);
        (self.wake)();
    }

    pub(super) fn open_delete_mission(&mut self, id: &str) {
        self.overflow_menu_open = false;
        let Some(summary) = self.summaries.iter().find(|row| row.id == id) else {
            return;
        };
        let mission_title = title(summary).to_owned();
        let revision = self
            .detail
            .snapshot
            .as_ref()
            .filter(|s| s.header.root.id == id)
            .map(|s| s.header.root.revision)
            .unwrap_or(summary.revision)
            .max(1);
        self.one_time.open_delete(
            &self.backend,
            &self.reads,
            &self.wake,
            id,
            &mission_title,
            revision,
        );
        (self.wake)();
    }

    pub(super) fn open_playbook(
        &mut self,
        template: codenomad_client::missions::Template,
        task_mode: codenomad_client::missions::TaskMode,
        trigger: &str,
    ) {
        self.reader.set_return_focus(trigger.to_owned());
        self.reader.open_playbook(template, task_mode);
        (self.wake)();
    }

    pub(super) fn ensure_one_time_catalog(&mut self) {
        self.one_time
            .ensure_catalog(&self.backend, &self.reads, &self.wake);
    }

    pub(super) fn load_followed_sources(&mut self, more: bool) {
        if self.one_time.busy {
            return;
        }
        if let Some(super::one_time::Mode::Create(draft)) = &mut self.one_time.mode
            && draft.uncertain_request.is_none()
        {
            draft
                .followed
                .load(&self.backend, self.project.as_deref(), &self.wake, more);
        }
    }

    pub(super) fn submit_one_time(&mut self) {
        if self.briefs.mode.is_some() || self.calendars.busy_mutation() {
            return;
        }
        if let Some(draft) = self.one_time.create_draft_mut()
            && let Some(calendar) = draft.calendar.as_ref()
        {
            let request = calendar
                .last_request
                .clone()
                .map_or_else(|| calendar.build_request(draft), Ok);
            match request {
                Ok(request) => {
                    let Some(calendar) = draft.calendar.as_mut() else {
                        return;
                    };
                    let check_first = calendar.last_request.replace(request.clone()).is_some();
                    self.calendars.save_new(
                        calendar.calendar_id.clone(),
                        request,
                        check_first,
                        &self.backend,
                        &self.wake,
                    );
                    draft.validation_error = None;
                }
                Err(error) => {
                    draft.validation_error = Some(error);
                    draft.profiles_open = true;
                }
            }
            return;
        }
        self.one_time.submit(&self.backend, &self.wake);
    }

    pub(super) fn reconcile_one_time_creation(&mut self) {
        self.one_time.reconcile_creation(&self.backend, &self.wake);
    }

    pub(super) fn retry_cleanup(&mut self, cleanup: &Cleanup) {
        self.one_time
            .retry_cleanup(&self.backend, cleanup, &self.wake);
    }

    pub(crate) fn invalidate(&mut self, change: Option<(&str, u64)>, now: f64) {
        if let Some((id, revision)) = change {
            if self.selected.as_deref() == Some(id)
                || self.reader.target().and_then(|t| t.mission_id()) == Some(id)
            {
                self.detail.observe(id, revision);
                self.observation.observe(revision);
            }
        } else {
            // A reconnect retires publication authority while keeping the display.
            self.selected_task_lookup_failed = None;
            self.mark_panel_flights(true, false, false);
            self.detail.cancel();
            self.observation.cancel();
            self.cancel_row_activities();
            self.calendars.on_reconnect();
            self.reader.invalidate();
            for lane in &mut self.lanes {
                if let Some((_, cancel)) = lane.active.take() {
                    cancel.cancel();
                }
            }
        }
        if (self.visible || self.reader.is_open()) && self.refresh_due.is_none() {
            self.refresh_due = Some(self.last_passive.map_or(now, |last| now.max(last + 1.5)));
            (self.wake)();
        }
    }

    pub(crate) fn refresh_when_due(&mut self, now: f64, tx: &mut rune::Tx) {
        self.now = now;
        self.observation.schedule(now, tx);
        if let Some(due) = self.row_activity_due {
            if due > now {
                tx.wake_at(due);
            } else {
                self.row_activity_due = None;
                self.sync_row_activities();
            }
        }
        if let Some(due) = self.refresh_due {
            if due > now {
                tx.wake_at(due);
            } else {
                self.refresh_due = None;
                self.last_passive = Some(now);
                self.refresh();
            }
        }
    }

    pub(crate) fn activity_changed(&mut self, now: f64, session: Option<&str>) {
        if self.visible {
            if self.selected.is_some() {
                self.observation.invalidate(now);
            }
            for (row, flag, marks) in
                row_probe_targets(&self.summaries, self.selected.as_deref(), &self.task_seen)
            {
                let can_change = marks
                    && self
                        .row_activities
                        .get(&row.id)
                        .filter(|(rev, _, _)| *rev == row.revision)
                        .and_then(|(_, _, entry)| entry.marks.as_deref())
                        .is_none_or(|marks| marks.tasks.iter().any(TaskMark::live));
                if !(flag || can_change) {
                    continue;
                }
                let family = self
                    .row_activities
                    .get(&row.id)
                    .filter(|(revision, epoch, _)| {
                        *revision == row.revision
                            && *epoch == self.row_activity_epoch
                            && !self.row_activity_flights.contains_key(&row.id)
                            && !self.row_chevron_flights.contains_key(&row.id)
                            && !self.row_activity_dirty.contains_key(&row.id)
                    })
                    .and_then(|(_, _, observation)| observation.family_sessions.as_ref());
                if session
                    .zip(family)
                    .is_none_or(|(session, family)| family.contains(session))
                {
                    self.row_activity_dirty
                        .entry(row.id.clone())
                        .or_default()
                        .add(session);
                }
            }
            if !self.row_activity_dirty.is_empty() {
                let due = self.row_activity_settled.map_or(now + 1.5, |last| {
                    (now + 1.5).max(last + ROW_ACTIVITY_INTERVAL)
                });
                self.row_activity_due = Some(
                    self.row_activity_due
                        .map_or(due, |previous| previous.min(due)),
                );
            }
            (self.wake)();
        } else if self.reader.is_open()
            && self.reader.target().and_then(|t| t.mission_id()).is_some()
        {
            self.observation.invalidate(now);
            (self.wake)();
        }
    }

    pub(super) fn more(&mut self, kind: Kind) {
        let lane = &self.lanes[kind as usize];
        if let Some(read) = lane.failed {
            self.start(kind, read);
        } else if self.has_more(kind) {
            self.start(kind, Read::More);
        }
    }

    pub(super) fn busy(&self, kind: Kind) -> bool {
        self.lanes[kind as usize].active.is_some()
    }

    pub(crate) fn matches(&self, backend: &Backend) -> bool {
        self.backend.workspace == backend.workspace
            && self.backend.base == backend.base
            && self.backend.client.same_connection(&backend.client)
    }

    pub(crate) fn supported(&self) -> bool {
        self.supported == Some(true)
    }

    pub(crate) fn probe(&mut self) {
        if self.supported.is_some() || self.probe_attempted {
            return;
        }
        self.probe_attempted = true;
        let backend = self.backend.clone();
        let (out, incoming) = bounded(1);
        let (cancel, signal) = CancelToken::new();
        self.capability = Some((cancel, incoming));
        let wake = self.wake.clone();
        let reads = self.reads.clone();
        platform::spawn(async move {
            let query = async || {
                signal
                    .with_background(&reads, async {
                        let response = backend
                            .client
                            .get(format!("{}api/meta", backend.base))
                            .send()
                            .await
                            .ok()?
                            .error_for_status()
                            .ok()?;
                        let value = codenomad_client::backend::read_json(response).await.ok()?;
                        Some(
                            value["capabilities"]
                                .as_array()?
                                .iter()
                                .any(|value| value == "missions"),
                        )
                    })
                    .await
                    .flatten()
            };
            let check = async {
                // Like Solid, give the failed initial metadata flight one recovery read.
                match query().await {
                    None if !signal.is_cancelled() => query().await,
                    result => result,
                }
            };
            if let Some(supported) = signal.run(check).await
                && !signal.is_cancelled()
                && out.send(supported).await.is_ok()
            {
                wake();
            }
        });
    }

    pub(crate) fn cancel_probe(&mut self) {
        self.capability = None;
        self.probe_attempted = false;
    }

    pub(super) fn failed(&self, kind: Kind) -> bool {
        self.lanes[kind as usize].failed.is_some()
    }

    pub(super) fn loaded(&self, kind: Kind) -> bool {
        self.lanes[kind as usize].window.is_some()
    }

    pub(super) fn has_more(&self, kind: Kind) -> bool {
        self.lanes[kind as usize]
            .window
            .as_ref()
            .is_some_and(|w| w.end < w.total)
    }

    pub(super) fn covered(&self, kind: Kind) -> bool {
        self.loaded(kind) && !self.has_more(kind) && !self.failed(kind) && !self.busy(kind)
    }

    fn start(&mut self, kind: Kind, read: Read) {
        if !self.visible || self.busy(kind) {
            return;
        }
        let lane = &mut self.lanes[kind as usize];
        let (offset, order) = match (read, &lane.window) {
            (Read::Refresh, _) => (0, None),
            (Read::More, Some(window)) if window.end < window.total => {
                (window.end, Some(window.order.as_str()))
            }
            _ => return,
        };
        let project = self.project.as_deref();
        let opened = match kind {
            Kind::Summaries => {
                self.backend
                    .mission_summaries(project, offset, order, lane.window.is_none())
            }
            Kind::Cleanups => self.backend.mission_cleanups(project, offset, order),
        };
        let Ok(opened) = opened else {
            lane.failed = Some(read);
            return;
        };
        self.serial = self.serial.wrapping_add(1);
        let serial = self.serial;
        let (cancel, signal) = CancelToken::new();
        lane.active = Some((serial, cancel));
        let reads = self.reads.clone();
        let out = self.out.clone();
        let wake = self.wake.clone();
        #[cfg(not(test))]
        let solid_scope = self
            .solid_task_seen_scope
            .clone()
            .filter(|_| kind == Kind::Summaries);
        platform::spawn(async move {
            let Some(page) = read_window(opened, &reads, &signal).await else {
                return;
            };
            #[cfg(not(test))]
            let solid_seen = match (solid_scope, &page) {
                (Some(scope), Ok(page)) if !signal.is_cancelled() => {
                    Some(super::task_seen::SolidSeen::load(&scope, page).await)
                }
                _ => None,
            };
            if !signal.is_cancelled()
                && out
                    .send(Completion {
                        kind,
                        read,
                        serial,
                        page,
                        #[cfg(not(test))]
                        solid_seen,
                    })
                    .await
                    .is_ok()
            {
                wake();
            }
        });
    }

    pub(crate) fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(supported) = self
            .capability
            .as_ref()
            .and_then(|(_, r)| r.try_recv().ok())
        {
            self.capability = None;
            self.supported = supported;
            changed = self.supported();
        }
        while let Ok(done) = self.incoming.try_recv() {
            let lane = &mut self.lanes[done.kind as usize];
            if lane
                .active
                .as_ref()
                .is_none_or(|(serial, _)| *serial != done.serial)
            {
                continue;
            }
            lane.active = None;
            changed = true;
            let owed = std::mem::take(&mut lane.owed);
            let keep_failed_more = done.read == Read::Refresh && lane.failed == Some(Read::More);
            let order = keep_failed_more
                .then(|| lane.window.as_ref().map(|w| w.order.clone()))
                .flatten();
            let outcome = done.page.map(|page| {
                self.accept(
                    done.kind,
                    done.read,
                    page,
                    #[cfg(not(test))]
                    done.solid_seen,
                )
            });
            match outcome {
                Ok(true) => {
                    let lane = &mut self.lanes[done.kind as usize];
                    lane.failed = order.map(|order| {
                        if lane
                            .window
                            .as_ref()
                            .is_some_and(|window| window.order == order)
                        {
                            Read::More
                        } else {
                            Read::Refresh
                        }
                    });
                    if owed {
                        self.start(done.kind, Read::Refresh);
                    }
                }
                Err(error) if error.is::<DirectoryChanged>() => {
                    self.lanes[done.kind as usize].failed = Some(Read::Refresh);
                }
                _ => self.lanes[done.kind as usize].failed = Some(done.read),
            }
        }
        if self.reader_suspended && self.reader.is_open() {
            self.reader_suspended = false;
            self.detail.refresh();
            self.observation.refresh();
        }
        if self.visible
            && let (Some(project), Some(id)) = (&self.project, &self.selected)
        {
            let revision = self
                .summaries
                .iter()
                .find(|row| row.id == *id)
                .map(|row| row.revision);
            let floor = self.detail.revision_floor(id, revision);
            changed |= self.observation.settle(floor, self.now, &self.wake);
            changed |= self.detail.poll(
                &self.backend,
                project,
                id,
                revision.max(self.observation.revision()),
                &self.reads,
                &self.wake,
            );
            if let Some(snapshot) = &self.detail.snapshot {
                changed |= self.observation.poll(
                    &self.backend,
                    project,
                    id,
                    snapshot.header.root.revision,
                    &self.reads,
                    &self.wake,
                );
                let coord = snapshot.header.root.coordinator_session_id();
                if let Some(live) = self.observation.row_activity(coord) {
                    let (revision, freshness, entry) =
                        self.row_activities.entry(id.clone()).or_insert_with(|| {
                            (snapshot.header.root.revision, 0, RowObservation::default())
                        });
                    if *revision <= snapshot.header.root.revision {
                        if *revision != snapshot.header.root.revision {
                            *revision = snapshot.header.root.revision;
                            *freshness = 0;
                            *entry = RowObservation::default();
                        }
                        changed |= entry.display != live;
                        entry.display = live;
                    }
                }
            }
        } else if self.reader.is_open()
            && let Some(project) = self
                .project
                .as_deref()
                .or_else(|| {
                    self.detail
                        .snapshot
                        .as_ref()
                        .map(|s| s.header.root.project_id())
                })
                .map(str::to_owned)
            && let Some(target_id) = self
                .reader
                .target()
                .and_then(|t| t.mission_id())
                .map(str::to_owned)
        {
            let revision = self
                .summaries
                .iter()
                .find(|row| row.id == target_id)
                .map(|row| row.revision);
            let floor = self.detail.revision_floor(&target_id, revision);
            changed |= self.observation.settle(floor, self.now, &self.wake);
            changed |= self.detail.poll(
                &self.backend,
                &project,
                &target_id,
                floor.max(self.observation.revision()),
                &self.reads,
                &self.wake,
            );
            if let Some(snapshot) = &self.detail.snapshot
                && snapshot.header.root.id == target_id
            {
                changed |= self.observation.poll(
                    &self.backend,
                    &project,
                    &target_id,
                    snapshot.header.root.revision,
                    &self.reads,
                    &self.wake,
                );
            }
        } else if self.selected.is_none() {
            self.detail.clear();
            self.observation = Observation::default();
            self.reader.follow_selection(None);
        }
        // Resolve or dispatch pending off-page task lookups AFTER detail.poll() so a lookup queued
        // behind Refresh/More/Attention starts in the same cycle once detail settles.
        let mut started_lookup = false;
        if let Some((mid, tkey)) = self
            .reader
            .pending_lookup()
            .map(|(m, k)| (m.to_owned(), k.to_owned()))
            && let Some((found, exhausted)) = self
                .detail
                .snapshot
                .as_ref()
                .filter(|s| s.header.root.id == mid)
                .map(|s| {
                    (
                        s.tasks
                            .find_by_key(&tkey)
                            .map(|t| (t.id.clone(), t.key.clone())),
                        s.tasks.len() >= s.header.tasks.page.total,
                    )
                })
        {
            if let Some((tid, key)) = found {
                self.selected_task = Some(SelectedTask {
                    mission_id: mid.clone(),
                    task_id: tid.clone(),
                    task_key: key.clone(),
                });
                self.acknowledge_task(&mid, &tid, &key);
                self.reader.resolve_lookup(mid, tid, key);
                changed = true;
            } else if self.detail.take_lookup_failed("", &tkey) {
                self.reader.fail_lookup_error(tkey);
                changed = true;
            } else if exhausted || self.detail.lookup_settled("", &tkey) {
                self.reader.fail_lookup(tkey);
                changed = true;
            } else if !self.detail.busy() {
                self.detail.lookup_task(None, Some(&tkey));
                started_lookup = true;
            }
        }
        let mut lookup_failed_for: Option<(String, String)> = None;
        if let Some(super::reader::ReaderTarget::Task {
            mission_id,
            task_id,
            task_key,
        }) = self.reader.target().cloned()
            && let Some((found, has_more)) = self
                .detail
                .snapshot
                .as_ref()
                .filter(|s| s.header.root.id == mission_id)
                .map(|s| {
                    (
                        s.tasks
                            .find_by_id_or_key(&task_id, &task_key)
                            .map(|t| (t.id.clone(), t.key.clone())),
                        s.tasks.len() < s.header.tasks.page.total,
                    )
                })
        {
            if let Some((id, key)) = found {
                self.reader.bind_task_identity(&mission_id, &id, &key);
                if self.reader.lookup_failed() == Some(key.as_str()) {
                    self.reader.clear_lookup_error();
                }
            } else if self.detail.take_lookup_failed(&task_id, &task_key) {
                lookup_failed_for = Some((task_id.clone(), task_key.clone()));
                self.reader.fail_lookup_error(task_key);
                changed = true;
            } else if !self.detail.busy()
                && self.reader.lookup_failed().is_none()
                && !self.detail.lookup_settled(&task_id, &task_key)
                && has_more
            {
                self.detail.lookup_task(
                    (!task_id.is_empty()).then_some(task_id.as_str()),
                    (!task_key.is_empty()).then_some(task_key.as_str()),
                );
                started_lookup = true;
            }
        }
        if let Some(st) = self.selected_task.clone() {
            if self.selected.as_deref() != Some(st.mission_id.as_str()) {
                self.selected_task = None;
                self.selected_task_lookup_failed = None;
                changed = true;
            } else if let Some(snap) = self
                .detail
                .snapshot
                .as_ref()
                .filter(|s| s.header.root.id == st.mission_id)
            {
                if let Some(task) = snap.tasks.find_by_id_or_key(&st.task_id, &st.task_key) {
                    self.selected_task_lookup_failed = None;
                    if st.task_id != task.id || st.task_key != task.key {
                        self.selected_task = Some(SelectedTask {
                            mission_id: st.mission_id,
                            task_id: task.id.clone(),
                            task_key: task.key.clone(),
                        });
                        changed = true;
                    }
                } else {
                    let has_more = snap.tasks.len() < snap.header.tasks.page.total;
                    let reader_consumed_failure =
                        lookup_failed_for.as_ref().is_some_and(|(fid, fkey)| {
                            (!fid.is_empty() && fid == &st.task_id)
                                || (!fkey.is_empty() && fkey == &st.task_key)
                        }) || self
                            .reader
                            .lookup_failed()
                            .is_some_and(|fkey| fkey == st.task_key);
                    let lookup_failed = reader_consumed_failure
                        || self.detail.take_lookup_failed(&st.task_id, &st.task_key);
                    let failed_key = (st.task_id.clone(), st.task_key.clone());
                    if lookup_failed {
                        if self.selected_task_lookup_failed.as_ref() != Some(&failed_key) {
                            self.selected_task_lookup_failed = Some(failed_key);
                            changed = true;
                        }
                    } else if !has_more || self.detail.lookup_settled(&st.task_id, &st.task_key) {
                        self.selected_task = None;
                        self.selected_task_lookup_failed = None;
                        changed = true;
                    } else if (self.visible || self.reader.is_open())
                        && !self.detail.busy()
                        && self.selected_task_lookup_failed.as_ref() != Some(&failed_key)
                    {
                        self.detail.lookup_task(
                            (!st.task_id.is_empty()).then_some(st.task_id.as_str()),
                            (!st.task_key.is_empty()).then_some(st.task_key.as_str()),
                        );
                        started_lookup = true;
                    }
                }
            }
        }
        if started_lookup
            && let Some(snapshot) = &self.detail.snapshot
            && let Some(project) = self
                .project
                .as_deref()
                .or(Some(snapshot.header.root.project_id()))
                .map(str::to_owned)
        {
            let target_id = snapshot.header.root.id.clone();
            changed |= self.detail.poll(
                &self.backend,
                &project,
                &target_id,
                None,
                &self.reads,
                &self.wake,
            );
        }
        let reader_project = self.project.as_deref().or_else(|| {
            self.detail
                .snapshot
                .as_ref()
                .map(|s| s.header.root.project_id())
        });
        changed |= self.reader.poll(
            &self.backend,
            reader_project,
            self.detail.snapshot.as_ref(),
            &self.reads,
            &self.wake,
        );
        let (cal_changed, cal_mutated, cal_created) =
            self.calendars
                .poll(self.visible, &self.backend, &self.reads, &self.wake);
        changed |= cal_changed;
        if self.calendars.take_creation_refusal()
            && let Some(calendar) = self
                .one_time
                .create_draft_mut()
                .and_then(|draft| draft.calendar.as_mut())
        {
            calendar.last_request = None;
        }
        if let Some((calendar_id, mission_id)) = cal_created {
            if self.one_time.settle_calendar_creation(&calendar_id)
                && let Some(id) = mission_id
            {
                let lane = &mut self.lanes[Kind::Summaries as usize];
                if let Some((_, cancel)) = lane.active.take() {
                    cancel.cancel();
                }
                lane.owed = false;
                self.select_mission(&id);
                self.expanded_missions.insert(id);
            }
        }
        if cal_mutated && self.visible {
            for kind in KINDS {
                if self.busy(kind) {
                    self.lanes[kind as usize].owed = true;
                } else {
                    self.start(kind, Read::Refresh);
                }
            }
        }
        let (one_time_changed, one_time_effect) = self.one_time.poll(&self.backend);
        changed |= one_time_changed;
        changed |= self.briefs.poll();
        match one_time_effect {
            super::one_time::PollEffect::None => {}
            super::one_time::PollEffect::Created(id) => {
                self.selected = Some(id.clone());
                self.expanded_missions.insert(id);
                self.refresh();
            }
            super::one_time::PollEffect::Updated => {
                self.detail.refresh();
                self.refresh();
            }
            super::one_time::PollEffect::Deleted(id) => {
                self.summaries.retain(|row| row.id != id);
                self.expanded_missions.remove(&id);
                self.row_activities.remove(&id);
                if self.selected.as_deref() == Some(id.as_str()) {
                    self.selected = None;
                    self.selected_task = None;
                    self.detail.clear();
                    self.observation = Observation::default();
                    self.reader.follow_selection(None);
                }
                self.refresh();
            }
            super::one_time::PollEffect::RefreshDirectory => {
                self.refresh();
            }
        }
        let mut row_activity_settled = false;
        while let Ok((id, revision, epoch, result)) = self.row_activity_in.try_recv() {
            if self
                .row_activity_flights
                .get(&id)
                .or_else(|| self.row_chevron_flights.get(&id))
                .is_none_or(|(flight_epoch, _)| *flight_epoch != epoch)
            {
                continue;
            }
            if let Ok(flag) = &result
                && flag.flag_only
            {
                if let Some(flight) = self.row_activity_flights.remove(&id) {
                    self.row_chevron_flights.insert(id.clone(), flight);
                    self.row_activity_settled = Some(self.now);
                    row_activity_settled = true;
                    if !flag.flag_attempted {
                        self.row_flag_deferred.insert(id.clone(), revision);
                    }
                }
                if flag.flag_attempted
                    && epoch == self.row_activity_epoch
                    && self
                        .summaries
                        .iter()
                        .any(|row| row.id == id && row.revision == revision)
                {
                    let current = self
                        .row_activity_dirty
                        .get(&id)
                        .is_none_or(|change| !change.affects(flag));
                    let (old_revision, freshness, entry) =
                        self.row_activities.entry(id).or_default();
                    if *old_revision != revision {
                        *old_revision = revision;
                        *freshness = 0;
                        *entry = RowObservation::default();
                    }
                    changed = true;
                    entry.display = flag.display;
                    entry.flag_questions.clone_from(&flag.flag_questions);
                    entry.family_sessions.clone_from(&flag.family_sessions);
                    if current {
                        *freshness = epoch;
                    }
                }
                continue;
            }
            if let Ok(stage) = &result
                && stage.marks_only
            {
                if epoch == self.row_activity_epoch
                    && self
                        .summaries
                        .iter()
                        .any(|row| row.id == id && row.revision == revision)
                {
                    let (old_revision, freshness, entry) =
                        self.row_activities.entry(id).or_default();
                    if *old_revision != revision {
                        *old_revision = revision;
                        *freshness = 0;
                        let display = entry.display;
                        *entry = RowObservation {
                            display,
                            ..RowObservation::default()
                        };
                    }
                    entry.marks.clone_from(&stage.marks);
                    changed = true;
                }
                continue;
            }
            if self.row_activity_flights.remove(&id).is_some() {
                self.row_activity_settled = Some(self.now);
                if result.is_err() {
                    self.row_flag_deferred.insert(id.clone(), revision);
                }
            }
            self.row_chevron_flights.remove(&id);
            self.row_activity_deferred.insert(id.clone(), revision);
            row_activity_settled = true;
            if let Ok(mut activity) = result
                && epoch == self.row_activity_epoch
                && self
                    .summaries
                    .iter()
                    .any(|row| row.id == id && row.revision == revision)
            {
                let answered_marks = activity.marks.is_some();
                if let Some((old_revision, _, old)) = self.row_activities.get_mut(&id) {
                    if activity.actors.is_none() && *old_revision == revision {
                        activity.actors = old.actors.take();
                        activity.native = std::mem::take(&mut old.native);
                        activity.task_questions = std::mem::take(&mut old.task_questions);
                    }
                    if *old_revision == revision {
                        if !answered_marks {
                            activity.marks = old.marks.take();
                        }
                        activity.detail_marks = old.detail_marks.take();
                    }
                    if !activity.flag_observed {
                        activity.display = old.display;
                        if *old_revision == revision {
                            activity.flag_questions = std::mem::take(&mut old.flag_questions);
                        }
                    }
                }
                let superseded = self
                    .row_activity_dirty
                    .get(&id)
                    .is_some_and(|change| change.affects(&activity));
                if !superseded {
                    self.row_activity_dirty.remove(&id);
                    if answered_marks {
                        self.row_activity_deferred.remove(&id);
                    }
                    if activity.flag_observed {
                        self.row_flag_deferred.remove(&id);
                    }
                }
                // Keep the last good display. An overlapping event fences this result's
                // family scope and owes one trailing read.
                activity.remove_settled_child_marks(|request| {
                    self.observation.request_pending(request)
                });
                self.row_activities
                    .insert(id, (revision, if superseded { 0 } else { epoch }, activity));
                changed = true;
            }
        }
        if row_activity_settled && self.visible {
            // A shortened marks page may have used acknowledgements that changed in flight.
            self.reopen_unseen_tail(None);
            self.sync_row_activities();
        }
        changed | self.poll_control_fields()
    }

    fn accept(
        &mut self,
        kind: Kind,
        read: Read,
        page: DirectoryPage,
        #[cfg(not(test))] solid_seen: Option<super::task_seen::SolidSeen>,
    ) -> bool {
        if self
            .project
            .as_ref()
            .is_some_and(|project| project != &page.project_id)
        {
            return false;
        }
        let lane = &mut self.lanes[kind as usize];
        if read == Read::More
            && lane.window.as_ref().is_none_or(|w| {
                page.window.order != w.order
                    || page.window.offset != w.end
                    || page.window.total != w.total
            })
        {
            return false;
        }
        if read == Read::Refresh
            && lane.window.as_ref().is_some_and(|w| {
                w.order == page.window.order
                    && w.total == page.window.total
                    && w.end > page.window.end
            })
        {
            return true;
        }
        match (kind, page.rows) {
            (Kind::Summaries, DirectoryRows::Summaries(rows)) => {
                if !merge(&mut self.summaries, lane, read, &page.window, rows, |row| {
                    (row.id.clone(), None)
                }) {
                    return false;
                }
                if (!self.seen_initialized && read == Read::Refresh) || read == Read::More {
                    if read == Read::Refresh {
                        self.seen_initialized = true;
                    }
                    for row in &self.summaries {
                        if row.status == Status::Completed {
                            self.seen_completed.insert(row.id.clone());
                        }
                    }
                }
                if self.task_seen.through.is_none() && read == Read::Refresh {
                    let baseline = self
                        .summaries
                        .iter()
                        .map(|row| row.updated_at)
                        .fold(0.0, f64::max);
                    #[cfg(not(test))]
                    let baseline = solid_seen
                        .as_ref()
                        .and_then(|solid| solid.baseline)
                        .map_or(baseline, |solid| solid as f64);
                    self.record_task_seen(Acknowledgement::Seed(baseline));
                }
                #[cfg(not(test))]
                if let Some(imported) = solid_seen {
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        self.solid_task_seen_scope = None;
                    }
                    self.record_task_seen(Acknowledgement::ImportSolid(std::sync::Arc::new(
                        imported,
                    )));
                }
                // A page that does not cover the directory cannot prove a selection is gone.
                if page.window.end == page.window.total {
                    if self
                        .selected
                        .as_ref()
                        .is_some_and(|id| !self.summaries.iter().any(|row| &row.id == id))
                    {
                        self.briefs.close_selected();
                        self.selected = None;
                        self.selected_task = None;
                        self.reader.follow_selection(None);
                    }
                    self.expanded_missions
                        .retain(|id| self.summaries.iter().any(|row| &row.id == id));
                }
                if self.visible && self.row_activity_due.is_none() {
                    self.row_activity_due = Some(self.now + 0.25);
                    (self.wake)();
                }
            }
            (Kind::Cleanups, DirectoryRows::Cleanups(rows)) => {
                if rows.iter().any(|row| {
                    self.cleanups.iter().any(|old| {
                        old.mission_id == row.mission_id
                            && old.deletion_id == row.deletion_id
                            && (old.request_id != row.request_id
                                || old.expected_revision != row.expected_revision
                                || old.delete_managed_sessions != row.delete_managed_sessions)
                    })
                }) || !merge(&mut self.cleanups, lane, read, &page.window, rows, |row| {
                    (row.mission_id.clone(), Some(row.deletion_id.clone()))
                }) {
                    return false;
                }
            }
            _ => return false,
        }
        if self
            .project
            .as_ref()
            .is_some_and(|id| id != &page.project_id)
        {
            self.one_time.reset_followed_scope();
            self.briefs.close();
        }
        self.project = Some(page.project_id);
        self.lanes[kind as usize].window = Some(page.window);
        true
    }

    pub(super) fn select(&mut self, id: &str) {
        if self.summaries.iter().any(|row| row.id == id) {
            self.select_mission(id);
        }
    }

    fn select_mission(&mut self, id: &str) {
        self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
        self.selected_task = None;
        self.selected_task_lookup_failed = None;
        self.overflow_menu_open = false;
        if self.selected.as_deref() != Some(id) {
            self.briefs.close_selected();
            if let Some(previous) = &self.selected {
                if let Some(snap) = &self.detail.snapshot
                    && snap.header.root.id == *previous
                    && let Some(summary) = self.summaries.iter().find(|row| row.id == *previous)
                {
                    let (revision, _, entry) =
                        self.row_activities.entry(previous.clone()).or_default();
                    if *revision != summary.revision {
                        *revision = summary.revision;
                        let display = entry.display;
                        *entry = RowObservation {
                            display,
                            ..RowObservation::default()
                        };
                    }
                    if entry
                        .marks
                        .as_ref()
                        .is_none_or(|marks| marks.revision < snap.header.root.revision)
                    {
                        entry.detail_marks =
                            Some(child_activity::Marks::from_detail(snap, summary.updated_at));
                    }
                }
                if let Some((revision, freshness, entry)) = self.row_activities.get_mut(previous) {
                    let actors = self.observation.actor_states();
                    if self.observation.revision() == Some(*revision)
                        && self.observation.has_current_page()
                    {
                        entry
                            .actors
                            .get_or_insert_with(HashMap::new)
                            .extend(actors.iter().map(|(id, state)| (id.clone(), *state)));
                    }
                    *freshness = 0;
                }
                self.row_activity_deferred.remove(previous);
                self.row_flag_deferred.remove(previous);
            }
            self.calendars.editor = None;
            self.control_fields.cancel();
            self.cancel_row_activities();
            self.detail.clear();
            self.observation.reset();
            self.selected = Some(id.into());
            if self
                .summaries
                .iter()
                .any(|row| row.id == id && row.status == Status::Completed)
            {
                self.seen_completed.insert(id.to_owned());
            }
            self.reader.follow_selection(Some(id));
            if self.visible {
                self.row_activity_due = Some(self.now + 0.5);
            }
        } else {
            self.detail.cancel_lookup();
            self.reader.follow_mission_selection(id);
        }
    }

    /// Single-selection task click (`MissionControl.tsx` `selectTask`): selects the task
    /// (replacing any mission highlight) and, only while a non-playbook reader is already open,
    /// follows the open reader to this task. Returns `true` when the open reader followed.
    pub(super) fn select_task(&mut self, mission_id: &str, task_id: &str, task_key: &str) -> bool {
        self.briefs.close_selected();
        let viewing = self.reader.is_viewing();
        if self.selected.as_deref() != Some(mission_id) {
            self.select(mission_id);
        } else {
            self.overflow_menu_open = false;
        }
        self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
        self.selected_task_lookup_failed = None;
        self.detail.cancel_lookup();
        self.reader.cancel_pending_lookup();
        self.selected_task = Some(SelectedTask {
            mission_id: mission_id.to_owned(),
            task_id: task_id.to_owned(),
            task_key: task_key.to_owned(),
        });
        self.acknowledge_task(mission_id, task_id, task_key);
        if viewing {
            self.reader.open_task(
                mission_id.to_owned(),
                task_id.to_owned(),
                task_key.to_owned(),
            );
            (self.wake)();
            true
        } else {
            false
        }
    }

    pub(super) fn acknowledge_task(&mut self, mission_id: &str, task_id: &str, task_key: &str) {
        if let Some(snap) = &self.detail.snapshot
            && snap.header.root.id == mission_id
            && let Some(task) = snap.tasks.find_by_id_or_key(task_id, task_key)
            && task.status == TaskStatus::Completed
        {
            self.record_task_seen(Acknowledgement::Task {
                mission: mission_id.into(),
                task: task.id.clone(),
                at: task.updated_at(),
            });
        }
    }

    pub(super) fn is_mission_expanded(&self, id: &str) -> bool {
        self.expanded_missions.contains(id)
    }

    pub(super) fn toggle_mission_expanded(&mut self, id: &str) {
        if self.expanded_missions.remove(id) {
            return;
        }
        self.expanded_missions.insert(id.to_owned());
        self.select(id);
    }

    pub(crate) fn has_eye_trigger(&self, key: &str) -> bool {
        if key == "mission-toolbar-overview" {
            self.selected.is_some()
        } else if key == "mission-editor-playbook" {
            self.one_time.is_open()
        } else if let Some(task_id) = key.strip_prefix("mission-task-select-") {
            self.detail
                .snapshot
                .as_ref()
                .is_some_and(|snap| snap.tasks.find_by_id_or_key(task_id, "").is_some())
        } else {
            false
        }
    }

    pub(super) fn row_activity(&self, item: &Summary) -> Option<RowActivity> {
        if self.selected.as_deref() == Some(item.id.as_str())
            && let Some(live) = self.observation.row_activity(&item.coordinator_session_id)
        {
            return Some(live);
        }
        self.row_activities
            .get(&item.id)
            .map(|(_, _, activity)| RowActivity {
                has_permission: self.closed_row_question(&item.id).is_some(),
                ..activity.display
            })
    }

    pub(super) fn child_activity(&self, item: &Summary) -> Option<SessionBadgeKind> {
        let row = self
            .row_activities
            .get(&item.id)
            .filter(|(rev, _, _)| *rev == item.revision)
            .map(|(_, _, row)| row);
        let selected = self.selected.as_deref() == Some(item.id.as_str());
        let actors = row.and_then(|row| row.actors.as_ref());
        let live = (selected && self.observation.has_current_page())
            .then(|| self.observation.actor_states());
        let native = row.map(|row| &row.native.states);
        let seen = |task: TaskFact<'_>| self.task_seen.seen(&item.id, task.id, task.updated_at);
        let detail = selected
            .then_some(self.detail.snapshot.as_ref())
            .flatten()
            .filter(|snap| {
                snap.header.root.id == item.id && snap.header.root.revision >= item.revision
            });
        let marks = row
            .into_iter()
            .flat_map(|row| [row.marks.as_deref(), row.detail_marks.as_ref()])
            .flatten();
        if let Some(revision) = marks.clone().map(|marks| marks.revision).max()
            && detail.is_none_or(|snap| snap.header.root.revision <= revision)
        {
            let current = marks.filter(|marks| marks.revision == revision);
            let detail = detail.filter(|snap| snap.header.root.revision == revision);
            let partial = current.clone().all(|marks| marks.partial)
                && detail.is_none_or(|snap| snap.tasks.len() < snap.header.tasks.page.total);
            return child_activity::activity(
                current
                    .clone()
                    .flat_map(|marks| marks.tasks.iter().map(TaskFact::from))
                    .chain(
                        detail
                            .into_iter()
                            .flat_map(|snap| snap.tasks.iter().map(TaskFact::from)),
                    ),
                partial,
                &item.coordinator_session_id,
                actors,
                live.as_deref(),
                native,
                &self.cached_session_activity,
                seen,
            );
        }
        let partial = task_marks_wanted(item, self.task_seen.through(&item.id))
            && detail.is_none_or(|snap| snap.tasks.len() < snap.header.tasks.page.total);
        child_activity::activity(
            detail
                .into_iter()
                .flat_map(|snap| snap.tasks.iter().map(TaskFact::from)),
            partial,
            &item.coordinator_session_id,
            actors,
            live.as_deref(),
            native,
            &self.cached_session_activity,
            seen,
        )
    }

    pub(super) fn unseen_children_through(&self, item: &Summary) -> Option<u64> {
        let marks = self
            .row_activities
            .get(&item.id)
            .filter(|(revision, _, _)| *revision == item.revision)
            .and_then(|(_, _, row)| row.marks.as_deref());
        let detail = self.detail.snapshot.as_ref().filter(|snap| {
            snap.header.root.id == item.id && snap.header.root.revision == item.revision
        });
        let mut tasks = marks
            .into_iter()
            .flat_map(|marks| marks.tasks.iter().map(TaskFact::from))
            .chain(
                detail
                    .into_iter()
                    .flat_map(|snap| snap.tasks.iter().map(TaskFact::from)),
            );
        tasks
            .any(|task| {
                task.status == TaskStatus::Completed
                    && !self.task_seen.seen(&item.id, task.id, task.updated_at)
            })
            .then_some(
                marks.map_or(item.updated_at, |marks| marks.through.max(item.updated_at)) as u64,
            )
    }

    pub(super) fn mark_children_read(&mut self, mission: &str, through: u64) {
        if self.summaries.iter().any(|row| row.id == mission) {
            self.record_task_seen(Acknowledgement::Through {
                mission: mission.into(),
                at: through,
            });
        }
    }

    fn record_task_seen(&mut self, acknowledgement: Acknowledgement) {
        let before = self.task_seen.clone();
        if self.task_seen.apply(&acknowledgement) {
            self.task_seen_changes.push(acknowledgement);
            self.reopen_unseen_tail(Some(&before));
        }
    }

    pub(crate) fn sync_task_seen(
        &mut self,
        shared: &mut super::TaskSeen,
        writes: &mut Vec<Acknowledgement>,
    ) -> bool {
        shared.restore_baseline(&self.task_seen);
        for acknowledgement in self.task_seen_changes.drain(..) {
            shared.apply(&acknowledgement);
            writes.push(acknowledgement);
        }
        if self.task_seen == *shared {
            return false;
        }
        let before = std::mem::replace(&mut self.task_seen, shared.clone());
        self.reopen_unseen_tail(Some(&before));
        true
    }

    #[cfg(not(test))]
    pub(crate) fn seed_solid_task_seen_scope(&mut self, scope: String) {
        self.solid_task_seen_scope = Some(scope);
    }

    pub(crate) fn session_activity(&mut self, states: HashMap<String, ActorState>) -> bool {
        if self.cached_session_activity == states {
            return false;
        }
        self.cached_session_activity = states;
        true
    }

    fn reopen_unseen_tail(&mut self, before: Option<&super::TaskSeen>) {
        let mut reread = before.is_some_and(|before| self.task_seen.lost_watermark(before));
        for (mission, (_, epoch, row)) in &mut self.row_activities {
            if row.marks.as_ref().is_some_and(|marks| {
                marks.needs_more(&self.task_seen, mission)
                    && (!self.row_activity_deferred.contains_key(mission)
                        || before.is_some_and(|before| !marks.needs_more(before, mission)))
            }) {
                *epoch = 0;
                self.row_activity_deferred.remove(mission);
                reread = true;
            }
        }
        if reread && self.visible {
            self.row_activity_due = Some(self.now);
            (self.wake)();
        }
    }

    #[cfg(test)]
    pub(super) fn fixture_row_activity(&mut self, id: &str, revision: u64, activity: RowActivity) {
        self.row_activities.insert(
            id.to_owned(),
            (
                revision,
                self.row_activity_epoch,
                RowObservation {
                    display: activity,
                    ..RowObservation::default()
                },
            ),
        );
    }

    fn cancel_row_activities(&mut self) {
        self.row_activity_due = None;
        for (_, (_, cancel)) in self
            .row_activity_flights
            .drain()
            .chain(self.row_chevron_flights.drain())
        {
            cancel.cancel();
        }
    }

    fn sync_row_activities(&mut self) {
        if !self.visible {
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        let current_ids: HashSet<&str> = self
            .summaries
            .iter()
            .filter(|row| {
                flag_probe_wanted(row) || task_marks_wanted(row, self.task_seen.through(&row.id))
            })
            .map(|row| row.id.as_str())
            .collect();
        self.row_activities
            .retain(|id, _| current_ids.contains(id.as_str()));
        for row in &self.summaries {
            if !flag_probe_wanted(row)
                && let Some((_, _, entry)) = self.row_activities.get_mut(&row.id)
            {
                entry.display = RowActivity::default();
            }
        }
        if self.busy(Kind::Summaries) {
            self.row_activity_due.get_or_insert(self.now + 0.25);
            return;
        }
        let mut active: Vec<_> =
            row_probe_targets(&self.summaries, self.selected.as_deref(), &self.task_seen)
                .map(|(row, flag, marks)| {
                    (
                        row.id.clone(),
                        row.revision,
                        row.coordinator_session_id.clone(),
                        marks,
                        flag,
                    )
                })
                .collect();
        active.sort_by_key(|(_, _, _, _, flag)| !flag);
        let probe_ids: HashSet<&str> = active.iter().map(|(id, ..)| id.as_str()).collect();
        self.row_activity_dirty
            .retain(|id, _| probe_ids.contains(id.as_str()));
        self.row_activity_deferred
            .retain(|id, _| probe_ids.contains(id.as_str()));
        self.row_flag_deferred
            .retain(|id, _| probe_ids.contains(id.as_str()));
        for (id, (_, epoch, observation)) in &mut self.row_activities {
            if !probe_ids.contains(id.as_str()) {
                *epoch = 0;
                observation.family_sessions = None;
            }
        }
        for lane in [
            &mut self.row_activity_flights,
            &mut self.row_chevron_flights,
        ] {
            lane.retain(|id, _| probe_ids.contains(id.as_str()));
        }
        let epoch = self.row_activity_epoch;
        let invalidate_due = self
            .row_activity_settled
            .is_none_or(|last| self.now >= last + ROW_ACTIVITY_INTERVAL);
        if !invalidate_due && !self.row_activity_dirty.is_empty() {
            self.row_activity_due =
                Some(self.row_activity_settled.map_or(self.now + 0.25, |last| {
                    (self.now + 0.25).max(last + ROW_ACTIVITY_INTERVAL)
                }));
            (self.wake)();
        }
        for (id, revision, coordinator, wants_marks, wants_flag) in active {
            let dirty = self.row_activity_dirty.contains_key(&id);
            if dirty && !invalidate_due {
                continue;
            }
            if dirty && wants_flag && self.row_activity_flights.is_empty() {
                // A fresh flag observation takes precedence over a slow follow-up
                // chevron read for this row. Its old result cannot settle the new flight.
                if self.row_chevron_flights.remove(&id).is_some() {
                    self.row_activity_epoch = self.row_activity_epoch.wrapping_add(1).max(1);
                    self.cancel_row_activities();
                    self.row_activity_due = Some(self.now);
                    (self.wake)();
                    return;
                }
            }
            if wants_flag && self.row_activity_flights.len() >= MAX_CONCURRENT_ROW_ACTIVITY_PROBES
                || !wants_flag && !self.row_chevron_flights.is_empty()
            {
                continue;
            }
            let wants_flag =
                wants_flag && (dirty || self.row_flag_deferred.get(&id) != Some(&revision));
            let wants_marks =
                wants_marks && (dirty || self.row_activity_deferred.get(&id) != Some(&revision));
            if !(wants_flag || wants_marks)
                || !dirty
                    && self.row_activities.get(&id).is_some_and(
                        |(rev, cached_epoch, observation)| {
                            *rev == revision
                                && *cached_epoch == epoch
                                && (!wants_flag || observation.flag_attempted)
                                && (!wants_flag
                                    && observation.marks.as_ref().is_some_and(|marks| {
                                        !marks.tasks.iter().any(TaskMark::live)
                                    })
                                    || observation.activity_attempted)
                        },
                    )
                || self
                    .row_activity_flights
                    .get(&id)
                    .or_else(|| self.row_chevron_flights.get(&id))
                    .is_some_and(|(flight_epoch, _)| *flight_epoch == epoch)
            {
                continue;
            }
            let cached_marks = self
                .row_activities
                .get(&id)
                .filter(|(rev, _, _)| *rev == revision)
                .and_then(|(_, _, old)| old.marks.as_ref())
                .filter(|marks| !marks.needs_more(&self.task_seen, &id))
                .cloned();
            let native_links = self
                .row_activities
                .get(&id)
                .map(|(_, _, old)| old.native.links.clone())
                .unwrap_or_default();
            // This read starts after the recorded activity. Only later events can supersede it.
            self.row_activity_dirty.remove(&id);
            if dirty {
                self.row_activity_deferred.remove(&id);
                self.row_flag_deferred.remove(&id);
            }
            let (cancel, signal) = CancelToken::new();
            let lane = if wants_flag {
                &mut self.row_activity_flights
            } else {
                &mut self.row_chevron_flights
            };
            if let Some((_, old)) = lane.insert(id.clone(), (epoch, cancel)) {
                old.cancel();
            }
            let reads = self.reads.clone();
            let out = self.row_activity_out.clone();
            let wake = self.wake.clone();
            let backend = self.backend.clone();
            let project = project.clone();
            let seen = self.task_seen.clone();
            let chevron_slot = self.row_chevron_slot.clone();
            platform::spawn(async move {
                let observe = async || {
                    let read = backend.mission_activity(&project, &id, 0, None)?;
                    read_window(read, &reads, &signal)
                        .await
                        .ok_or("cancelled Mission row observation")?
                };
                let work = async {
                    let mut observation = RowObservation {
                        marks: cached_marks,
                        flag_attempted: wants_flag,
                        ..RowObservation::default()
                    };
                    let first = if wants_flag {
                        match timeout(Duration::from_secs(30), observe()).await {
                            Some(Ok(page)) if page.revision >= revision => {
                                observation.display =
                                    RowActivity::from_activity(&page, &coordinator);
                                observation.flag_observed = true;
                                if page.revision == revision {
                                    observation.flag_questions.extend(
                                        page.questions
                                            .iter()
                                            .filter(|question| {
                                                question.actor_session_id == coordinator
                                            })
                                            .cloned(),
                                    );
                                }
                                if wants_marks && !signal.is_cancelled() {
                                    // The existing flag has its own read deadline. A stalled
                                    // task scan or native lookup cannot hide its observation.
                                    let flag = RowObservation {
                                        display: observation.display,
                                        flag_questions: observation.flag_questions.clone(),
                                        family_sessions: page
                                            .family_sessions
                                            .clone()
                                            .filter(|_| page.revision == revision),
                                        flag_only: true,
                                        flag_attempted: true,
                                        ..RowObservation::default()
                                    };
                                    if out
                                        .send((id.clone(), revision, epoch, Ok(flag)))
                                        .await
                                        .is_ok()
                                    {
                                        wake();
                                    }
                                }
                                Some(page)
                            }
                            _ if wants_marks => {
                                let flag = RowObservation {
                                    flag_only: true,
                                    ..RowObservation::default()
                                };
                                if !signal.is_cancelled()
                                    && out
                                        .send((id.clone(), revision, epoch, Ok(flag)))
                                        .await
                                        .is_ok()
                                {
                                    wake();
                                }
                                None
                            }
                            _ => return Err("Mission row observation unavailable".into()),
                        }
                    } else {
                        None
                    };
                    let _permit = if wants_marks {
                        Some(chevron_slot.acquire().await)
                    } else {
                        None
                    };
                    if wants_marks && observation.marks.is_none() {
                        observation.marks = child_activity::read_marks(
                            &backend, &project, &id, revision, &seen, &reads, &signal,
                        )
                        .await
                        .ok()
                        .map(Arc::new);
                        if observation.marks.is_some() && !signal.is_cancelled() {
                            let stage = RowObservation {
                                marks: observation.marks.clone(),
                                marks_only: true,
                                ..RowObservation::default()
                            };
                            if out
                                .send((id.clone(), revision, epoch, Ok(stage)))
                                .await
                                .is_ok()
                            {
                                wake();
                            }
                        }
                    }
                    let task = async {
                        let needs_actors = observation
                            .marks
                            .as_ref()
                            .is_none_or(|marks| marks.tasks.iter().any(TaskMark::live));
                        observation.activity_attempted =
                            first.is_some() || wants_marks && needs_actors;
                        if observation.activity_attempted {
                            let read = match first {
                                Some(activity)
                                    if observation.marks.as_ref().is_some_and(|marks| {
                                        marks.revision > activity.revision
                                    }) && needs_actors =>
                                {
                                    observe().await
                                }
                                Some(activity) => Ok(activity),
                                None => observe().await,
                            };
                            let mut activity = match read {
                                Ok(activity) => activity,
                                Err(_) if observation.marks.is_some() => return Ok(observation),
                                Err(error) => return Err(error),
                            };
                            if activity.revision < revision {
                                return Ok(observation);
                            }
                            if wants_flag {
                                observation.display =
                                    RowActivity::from_activity(&activity, &coordinator);
                                observation.flag_observed = true;
                            }
                            if activity.revision
                                == observation
                                    .marks
                                    .as_ref()
                                    .map_or(revision, |marks| marks.revision)
                            {
                                observation.family_sessions = activity
                                    .family_sessions
                                    .take()
                                    .filter(|_| activity.revision == revision);
                                if wants_marks {
                                    let child_activity::ActorEvidence {
                                        states: mut actors,
                                        mut children,
                                        questions,
                                    } = child_activity::actor_evidence(
                                        &backend, &project, &id, activity, &reads, &signal,
                                    )
                                    .await;
                                    observation.task_questions = questions;
                                    if let Some(marks) = &observation.marks {
                                        child_activity::native::fill_unknown_actors(
                                            &backend,
                                            &coordinator,
                                            &marks.tasks,
                                            &mut actors,
                                            &reads,
                                            &signal,
                                        )
                                        .await;
                                        if observation.family_sessions.is_none()
                                            && marks.tasks.iter().any(|task| {
                                                child_activity::needs_native(task, &coordinator)
                                            })
                                        {
                                            let direct = child_activity::native::children(
                                                &backend,
                                                &project,
                                                &coordinator,
                                                &reads,
                                                &signal,
                                            )
                                            .await;
                                            for child in direct {
                                                if !children
                                                    .iter()
                                                    .any(|old| old.session_id == child.session_id)
                                                {
                                                    children.push(child);
                                                }
                                            }
                                        }
                                        observation.native = child_activity::native::observe(
                                            &backend,
                                            &id,
                                            &coordinator,
                                            &marks.tasks,
                                            &children,
                                            &native_links,
                                            &reads,
                                            &signal,
                                        )
                                        .await;
                                    }
                                    observation.actors = Some(actors);
                                } else {
                                    observation.actors = Some(HashMap::new());
                                }
                            } else {
                                observation.actors = Some(HashMap::new());
                            }
                        }
                        Ok(observation)
                    };
                    timeout(Duration::from_secs(30), task)
                        .await
                        .ok_or("Mission chevron observation timed out")?
                };
                if let Some(result) = signal.run(work).await
                    && !signal.is_cancelled()
                    && out.send((id, revision, epoch, result)).await.is_ok()
                {
                    wake();
                }
            });
        }
    }

    pub(super) fn shown_rows(&self) -> impl Iterator<Item = &Summary> {
        let filter = self.filter.text.trim().to_lowercase();
        self.summaries.iter().filter(move |row| {
            self.selected.as_deref() == Some(&row.id)
                || filter.is_empty()
                || title(row).to_lowercase().contains(&filter)
        })
    }
}

pub(super) fn title(row: &Summary) -> &str {
    row.title
        .as_deref()
        .filter(|text| !text.is_empty())
        .unwrap_or(&row.objective)
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.suspend();
    }
}

fn merge<T>(
    display: &mut Vec<T>,
    lane: &mut Lane,
    read: Read,
    window: &Window,
    rows: Vec<T>,
    key: impl Fn(&T) -> (String, Option<String>),
) -> bool {
    if read == Read::Refresh {
        lane.seen.clear();
    } else if rows.iter().any(|row| lane.seen.contains(&key(row))) {
        return false;
    }
    // Current-order rows are a prefix; keep the previous snapshot's unvisited rows after it.
    let previous = std::mem::take(display);
    let prefix = lane.seen.len();
    lane.seen.extend(rows.iter().map(&key));
    let mut previous = previous.into_iter();
    display.extend(previous.by_ref().take(prefix));
    display.extend(rows);
    if window.end != window.total {
        display.extend(previous.filter(|row| !lane.seen.contains(&key(row))));
    }
    true
}

#[cfg(test)]
mod tests;
