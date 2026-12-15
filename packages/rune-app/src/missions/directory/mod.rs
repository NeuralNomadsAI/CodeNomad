mod actions;
mod lanes;
mod poll;
mod row_activity;
mod row_probes;
mod selection;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_interaction;
#[cfg(test)]
mod tests_panel;

use self::row_activity::{RowInvalidation, RowObservation};
use super::{
    detail::{CancelToken, Detail},
    observation::Observation,
    reader::Reader,
    task_seen::Acknowledgement,
};
use crate::platform::{self, reads::Reads};
#[cfg(test)]
use codenomad_client::missions::{DirectoryPage, DirectoryRows};
use codenomad_client::{
    Receiver, Sender, Wake,
    backend::Backend,
    bounded,
    history::Result,
    missions::{ActorState, Cleanup, DirectoryPage as Page, Summary, Window},
};
use rune::edit::TextEdit;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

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
    failed: bool,
    owed: bool,
    seen: HashSet<(String, Option<String>)>,
}

struct Completion {
    kind: Kind,
    read: Read,
    serial: u64,
    page: Result<Page>,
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
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct SelectedTask {
    pub mission_id: String,
    pub task_id: String,
    pub task_key: String,
}

struct PendingConversation {
    epoch: (u64, u64),
    ticket: Option<u64>,
    question: Option<codenomad_client::missions::RequestIdentity>,
}

pub(crate) struct Panel {
    /// Preferences → General `confirmMissionDelete`, refreshed by the workspace poll.
    pub(crate) confirm_delete: bool,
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
    pub(super) follow_conversation: bool,
    pending_conversation: Option<PendingConversation>,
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
    pub(super) seen_completed: HashMap<String, Option<u64>>,
    initial_rows: Option<HashSet<String>>,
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
    /// Whether the one-time Mission delete confirmation is shown.
    pub(crate) fn deleting(&self) -> bool {
        self.one_time.delete_dialog().is_some()
    }

    pub(crate) fn is_composing(&self) -> bool {
        self.filter.is_composing()
            || self.calendars.is_composing()
            || self.one_time.is_composing()
            || self.briefs.is_composing()
    }

    pub(super) fn inline_form_open(&self) -> bool {
        self.one_time.is_open() || self.calendars.editor.is_some() || self.briefs.mode.is_some()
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
            follow_conversation: false,
            pending_conversation: None,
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
            seen_completed: HashMap::new(),
            initial_rows: Some(HashSet::new()),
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
            confirm_delete: true,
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

    fn mark_panel_flights(
        &mut self,
        include_detail: bool,
        include_control: bool,
        include_probe: bool,
    ) {
        if include_detail {
            self.cached_session_activity.clear();
            self.detail.mark_cancel();
            self.observation.mark_cancel();
            self.reader.mark_cancel_goal();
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
            self.resume_visible_reads();
        }
        (self.wake)();
    }

    pub(crate) fn has_reader(&self) -> bool {
        self.reader.is_open()
    }

    pub(crate) fn on_goal_changed(
        &mut self,
        workspace: &str,
        session: &str,
        snapshot: &codenomad_client::session_goal::Snapshot,
    ) {
        self.reader.on_goal_changed(workspace, session, snapshot);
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
                parent_id: None,
                root_id: None,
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

    pub(crate) fn take_goal_errors(&mut self) -> Vec<(Backend, String)> {
        self.reader.take_goal_errors()
    }

    #[cfg(test)]
    pub(super) fn fixture_set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    #[cfg(test)]
    pub(in crate::missions) fn fixture_seed_summaries(
        &mut self,
        project: &str,
        rows: Vec<Summary>,
    ) {
        self.supported = Some(true);
        self.probe_attempted = true;
        self.visible = true;
        self.project = Some(project.to_owned());
        let total = rows.len() as u64;
        self.summaries = rows;
        let lane = &mut self.lanes[Kind::Summaries as usize];
        if let Some((_, cancel)) = lane.active.take() {
            cancel.cancel();
        }
        lane.owed = false;
        lane.failed = false;
        lane.window = Some(Window {
            order: "order-1".into(),
            offset: 0,
            end: total,
            total,
        });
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

    fn resume_visible_reads(&mut self) {
        self.refresh();
        if self.visible {
            self.one_time.resume_reads(
                &self.backend,
                &self.reads,
                &self.wake,
                self.project.as_deref(),
            );
        }
    }

    pub(crate) fn show(&mut self, show: bool) {
        if self.visible == show {
            return;
        }
        self.visible = show;
        if show {
            self.resume_visible_reads();
        } else {
            self.pending_conversation = None;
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

    pub(super) fn shown_rows(&self) -> impl Iterator<Item = &Summary> {
        let filter = self.filter.text.trim().to_lowercase();
        self.summaries
            .iter()
            .filter(move |row| filter.is_empty() || title(row).to_lowercase().contains(&filter))
    }

    pub(super) fn visible_mission_tree(&self) -> Vec<VisibleMissionRow<'_>> {
        let rows: Vec<&Summary> = self.shown_rows().collect();
        let filter_active = !self.filter.text.trim().is_empty();
        project_mission_tree(&rows, &self.expanded_missions, filter_active)
    }
}

#[derive(Debug)]
pub(super) struct VisibleMissionRow<'a> {
    pub summary: &'a Summary,
    pub depth: usize,
    pub has_children: bool,
    pub pos_in_set: usize,
    pub set_size: usize,
}

/// Projects filtered Mission rows into a deterministic, cycle-safe depth-first tree
/// ordered by `parent_id`. Roots (missing or absent parent) sit at depth 0; children
/// appear immediately below their parent when the parent is expanded or a filter is active.
pub(super) fn project_mission_tree<'a>(
    rows: &[&'a Summary],
    expanded: &HashSet<String>,
    filter_active: bool,
) -> Vec<VisibleMissionRow<'a>> {
    let mut id_to_index: HashMap<&str, usize> = HashMap::with_capacity(rows.len());
    for (idx, row) in rows.iter().enumerate() {
        id_to_index.entry(row.id.as_str()).or_insert(idx);
    }
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); rows.len()];
    let mut natural_roots = Vec::new();
    for (idx, row) in rows.iter().enumerate() {
        let parent_idx = row
            .parent_id
            .as_deref()
            .filter(|&pid| pid != row.id)
            .and_then(|pid| id_to_index.get(pid).copied());
        match parent_idx {
            Some(parent) => children[parent].push(idx),
            None => natural_roots.push(idx),
        }
    }
    // Track nodes reachable from natural roots so collapsed subtrees are never emitted as cycles.
    let mut reachable = vec![false; rows.len()];
    let mut stack = natural_roots.clone();
    while let Some(idx) = stack.pop() {
        if reachable[idx] {
            continue;
        }
        reachable[idx] = true;
        stack.extend(children[idx].iter().copied());
    }
    let mut roots = natural_roots;
    for idx in 0..rows.len() {
        if !reachable[idx] {
            roots.push(idx);
            let mut cycle_stack = vec![idx];
            while let Some(cur) = cycle_stack.pop() {
                if reachable[cur] {
                    continue;
                }
                reachable[cur] = true;
                cycle_stack.extend(children[cur].iter().copied());
            }
        }
    }
    fn visit_siblings<'a>(
        siblings: &[usize],
        depth: usize,
        rows: &[&'a Summary],
        children: &[Vec<usize>],
        expanded: &HashSet<String>,
        filter_active: bool,
        visited: &mut [bool],
        out: &mut Vec<VisibleMissionRow<'a>>,
    ) {
        let active: Vec<usize> = siblings
            .iter()
            .copied()
            .filter(|&idx| !visited[idx])
            .collect();
        let set_size = active.len();
        for (pos, idx) in active.into_iter().enumerate() {
            if visited[idx] {
                continue;
            }
            visited[idx] = true;
            let has_children = children[idx].iter().any(|&child| !visited[child]);
            out.push(VisibleMissionRow {
                summary: rows[idx],
                depth,
                has_children,
                pos_in_set: pos + 1,
                set_size,
            });
            if has_children && (filter_active || expanded.contains(&rows[idx].id)) {
                visit_siblings(
                    &children[idx],
                    depth + 1,
                    rows,
                    children,
                    expanded,
                    filter_active,
                    visited,
                    out,
                );
            }
        }
    }
    let mut out = Vec::with_capacity(rows.len());
    let mut visited = vec![false; rows.len()];
    visit_siblings(
        &roots,
        0,
        rows,
        &children,
        expanded,
        filter_active,
        &mut visited,
        &mut out,
    );
    out
}

/// The newest revision known for Mission `id` with its title: its row, or the loaded detail when
/// at least as new (a row beyond the first page keeps its revision until the directory reloads).
pub(super) fn delete_target(
    summaries: &[Summary],
    detail: &Detail,
    id: &str,
) -> Option<(u64, String)> {
    let row = summaries
        .iter()
        .find(|row| row.id == id)
        .map(|row| (row.revision, title(row).to_owned()));
    let detail = detail
        .snapshot
        .as_ref()
        .filter(|s| s.header.root.id == id)
        .map(|s| {
            let root = &s.header.root;
            let name = root.title.as_deref().filter(|text| !text.is_empty());
            (root.revision, name.unwrap_or(&root.excerpt).to_owned())
        });
    match (row, detail) {
        (Some(row), Some(detail)) => Some(if detail.0 >= row.0 { detail } else { row }),
        (row, detail) => row.or(detail),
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
