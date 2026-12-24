mod body_cache;
mod compare_view;
mod coordinator_goal;
mod graph_view;
mod overview_view;
mod playbook_view;
mod reports;
mod sections;
mod task_view;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_regressions;
pub(super) mod view;

use self::body_cache::{BodyCache, Version};
pub(super) use self::body_cache::{BodyKey, BodyStatus, BodyView};
use self::reports::{current_task_report, overview_progress, task_history_reports};
use super::detail::{CancelToken, Snapshot};
use crate::platform::{self, reads::Reads};
use codenomad_client::{
    Receiver, Wake,
    backend::Backend,
    bounded,
    missions::{ContentSelector, PlaybookDetails, Report, TaskMode, Template},
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ReaderTarget {
    Overview {
        mission_id: String,
    },
    Task {
        mission_id: String,
        task_id: String,
        task_key: String,
    },
    Playbook {
        template: Template,
    },
}

impl ReaderTarget {
    pub(crate) fn mission_id(&self) -> Option<&str> {
        match self {
            Self::Overview { mission_id } | Self::Task { mission_id, .. } => Some(mission_id),
            Self::Playbook { .. } => None,
        }
    }
}

#[derive(Default)]
pub(crate) struct Reader {
    target: Option<ReaderTarget>,
    cache: BodyCache,
    pages: HashMap<String, usize>,
    disclosures: HashSet<String>,
    return_focus: Option<String>,
    focus_close_pending: bool,
    navigation_epoch: u64,
    playbooks: Option<PlaybookDetails>,
    playbook_failed: bool,
    playbook_flight: Option<(CancelToken, Receiver<Option<PlaybookDetails>>)>,
    coordinator_goal: coordinator_goal::CoordinatorGoal,
    /// The overview shows the node view; kept while reading other targets.
    graph: bool,
}

impl Reader {
    pub(crate) fn is_open(&self) -> bool {
        self.target.is_some()
    }

    pub(super) fn is_viewing(&self) -> bool {
        matches!(
            self.target,
            Some(ReaderTarget::Overview { .. } | ReaderTarget::Task { .. })
        )
    }

    pub(super) fn show_graph(&mut self, graph: bool) {
        self.graph = graph;
    }

    pub(super) fn is_graph_open(&self) -> bool {
        self.graph && matches!(self.target, Some(ReaderTarget::Overview { .. }))
    }

    pub(crate) fn target(&self) -> Option<&ReaderTarget> {
        self.target.as_ref()
    }

    pub(crate) fn is_overview_open(&self, mission_id: &str) -> bool {
        matches!(
            &self.target,
            Some(ReaderTarget::Overview { mission_id: id }) if id == mission_id
        )
    }

    pub(crate) fn is_task_open(&self, mission_id: &str, task_id: &str) -> bool {
        matches!(
            &self.target,
            Some(ReaderTarget::Task { mission_id: mid, task_id: tid, .. })
                if mid == mission_id && !tid.is_empty() && tid == task_id
        )
    }

    pub(crate) fn set_return_focus(&mut self, key: String) {
        if !key.is_empty() {
            self.return_focus = Some(key);
        }
    }

    pub(crate) fn take_return_focus(&mut self) -> Option<String> {
        self.return_focus.take()
    }

    pub(crate) fn take_focus_close(&mut self) -> bool {
        std::mem::take(&mut self.focus_close_pending)
    }

    pub(super) fn navigation_epoch(&self) -> u64 {
        self.navigation_epoch
    }

    pub(crate) fn open_playbook(&mut self, template: Template) {
        let next = ReaderTarget::Playbook { template };
        if self.target.as_ref() != Some(&next) {
            self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
            self.cache.cancel_all_flights();
            self.pages.clear();
            self.disclosures.clear();
            self.target = Some(next);
        }
    }

    pub(super) fn playbook_details(&self) -> Option<&PlaybookDetails> {
        self.playbooks.as_ref()
    }

    pub(super) fn playbook_failed(&self) -> bool {
        self.playbook_failed
    }

    pub(super) fn retry_playbook(&mut self) {
        if matches!(self.target, Some(ReaderTarget::Playbook { .. })) {
            self.playbook_failed = false;
        }
    }

    pub(crate) fn open_overview(&mut self, mission_id: String) {
        self.playbook_flight = None;
        let next = ReaderTarget::Overview { mission_id };
        if self.target.as_ref() != Some(&next) {
            self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
            self.cache.cancel_all_flights();
            self.pages.clear();
            self.disclosures.clear();
            self.target = Some(next);
        }
    }

    pub(crate) fn open_task(&mut self, mission_id: String, task_id: String, task_key: String) {
        self.playbook_flight = None;
        let next = ReaderTarget::Task {
            mission_id,
            task_id,
            task_key,
        };
        if self.target.as_ref() != Some(&next) {
            self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
            self.cache.cancel_all_flights();
            self.pages.clear();
            self.disclosures.clear();
            self.target = Some(next);
        }
    }

    pub(super) fn bind_task_identity(&mut self, mission_id: &str, id: &str, key: &str) {
        if let Some(ReaderTarget::Task {
            mission_id: mid,
            task_id,
            task_key,
        }) = &mut self.target
            && mid == mission_id
            && (task_id == id || (task_id.is_empty() && task_key == key))
        {
            if task_id != id {
                *task_id = id.to_owned();
            }
            if task_key != key {
                *task_key = key.to_owned();
            }
        }
    }

    pub(crate) fn close(&mut self) {
        if self.target.is_some() {
            self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
        }
        self.cache.cancel_all_flights();
        self.playbook_flight = None;
        self.target = None;
        self.pages.clear();
        self.disclosures.clear();
        self.focus_close_pending = false;
        self.cache.evict_unused(&HashSet::new());
        self.coordinator_goal.clear();
    }

    pub(crate) fn suspend(&mut self) {
        self.playbook_flight = None;
        self.cache.cancel_all_flights();
        self.coordinator_goal.suspend();
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        self.cache.retained_bytes()
    }

    pub(crate) fn evict_cache(&mut self) -> usize {
        self.cache.evict_all()
    }

    #[cfg(test)]
    pub(crate) fn fixture_cache_body(&mut self, mission_id: &str, text: String) {
        self.cache.fixture_insert_body(
            (
                mission_id.into(),
                "fixture".into(),
                ContentSelector::mission("summary"),
            ),
            text,
        );
    }

    pub(crate) fn invalidate(&mut self) {
        self.cache.invalidate_all();
        self.playbook_flight = None;
        self.playbook_failed = false;
        self.coordinator_goal.invalidate();
    }

    pub(crate) fn follow_selection(&mut self, selected: Option<&str>) {
        let Some(current_mission) = self.target.as_ref().and_then(ReaderTarget::mission_id) else {
            return;
        };
        match selected {
            None => self.close(),
            Some(id) if id != current_mission => self.open_overview(id.to_owned()),
            Some(_) => {}
        }
    }

    /// Re-selecting the mission row while a task of that same mission is open in the reader
    /// switches the reader back to that mission's overview (`MissionControl.tsx` `followReader`).
    pub(super) fn follow_mission_selection(&mut self, id: &str) {
        if matches!(&self.target, Some(ReaderTarget::Task { .. })) {
            self.open_overview(id.to_owned());
        }
    }

    pub(super) fn page(&self, section: &str) -> usize {
        self.pages.get(section).copied().unwrap_or(0)
    }

    pub(super) fn set_page(&mut self, section: &str, page: usize) {
        self.pages.insert(section.to_owned(), page);
    }

    pub(super) fn is_disclosure_open(&self, id: &str) -> bool {
        self.disclosures.contains(id)
    }

    pub(super) fn toggle_disclosure(&mut self, id: &str) {
        if !self.disclosures.remove(id) {
            self.disclosures.insert(id.to_owned());
        }
    }

    pub(super) fn retry(&mut self, key: &BodyKey) {
        self.cache.retry(key);
    }

    pub(crate) fn take_auth_expired(&mut self) -> Option<Backend> {
        self.cache
            .take_auth_expired()
            .or_else(|| self.coordinator_goal.take_auth_expired())
    }

    pub(super) fn take_goal_errors(&mut self) -> Vec<(Backend, String)> {
        self.coordinator_goal.take_errors()
    }

    pub(super) fn mark_cancel_goal(&self) {
        self.coordinator_goal.mark_cancel();
    }

    pub(super) fn body_view(
        &self,
        project_id: &str,
        mission_id: &str,
        selector: &ContentSelector,
    ) -> BodyView<'_> {
        let key = (
            project_id.to_owned(),
            mission_id.to_owned(),
            selector.clone(),
        );
        self.cache.body_view(&key)
    }

    pub(super) fn poll(
        &mut self,
        backend: &Backend,
        project_id: Option<&str>,
        snapshot: Option<&Snapshot>,
        reads: &Reads,
        wake: &Wake,
    ) -> bool {
        let mut changed = false;
        if let Some(result) = self
            .playbook_flight
            .as_ref()
            .and_then(|(_, inbox)| inbox.try_recv().ok())
        {
            self.playbook_flight = None;
            self.playbook_failed = result.is_none();
            self.playbooks = result;
            changed = true;
        }
        if matches!(self.target, Some(ReaderTarget::Playbook { .. }))
            && self.playbooks.is_none()
            && !self.playbook_failed
            && self.playbook_flight.is_none()
        {
            let (cancel, signal) = CancelToken::new();
            let (out, inbox) = bounded(1);
            self.playbook_flight = Some((cancel, inbox));
            let backend = backend.clone();
            let wake = wake.clone();
            platform::spawn(async move {
                let res = signal
                    .run(backend.mission_playbooks(TaskMode::Native))
                    .await;
                if let Some(res) = res
                    && !signal.is_cancelled()
                    && out.send(res.ok()).await.is_ok()
                {
                    wake();
                }
            });
        }

        let active_snap = self.target.as_ref().and_then(|target| {
            let mid = target.mission_id()?;
            let project_id = project_id?;
            let snapshot = snapshot.filter(|s| s.header.root.id == mid)?;
            Some((target.clone(), project_id, snapshot))
        });

        changed |= self.cache.poll_flights(backend);
        changed |= self
            .coordinator_goal
            .poll(backend, self.target.as_ref(), snapshot, reads, wake);

        let Some((target, project_id, snapshot)) = active_snap else {
            return changed;
        };
        let demands = self.collect_demands(&target, project_id, snapshot);
        changed |= self
            .cache
            .drive(backend, snapshot.header.root.revision, demands, reads, wake);
        changed
    }

    fn collect_demands(
        &self,
        target: &ReaderTarget,
        project_id: &str,
        snapshot: &Snapshot,
    ) -> Vec<(BodyKey, Version)> {
        let Some(mission_id) = target.mission_id() else {
            return Vec::new();
        };
        let mut wanted = Vec::new();
        match target {
            ReaderTarget::Overview { .. } if self.graph => {}
            ReaderTarget::Overview { .. } => {
                let root = &snapshot.header.root;
                if root.body("summary").is_none_or(|b| b.characters == 0) {
                    let (recorded, blockers) = overview_progress(snapshot);
                    for (_, report) in recorded.into_iter().chain(blockers) {
                        wanted.extend(result_demand(report, "summary"));
                    }
                }
                for field in ["summary", "objective", "notes"] {
                    if let Some(body) = root.body(field) {
                        let version = Version {
                            at: root.updated_at,
                            results: 0,
                            characters: body.characters,
                        };
                        wanted.push((ContentSelector::mission(field), version));
                    }
                }
            }
            ReaderTarget::Task {
                task_id, task_key, ..
            } => {
                if let Some(task) = snapshot.tasks.find_by_id_or_key(task_id, task_key) {
                    let step = |field: &str, characters: u64| {
                        let version = Version {
                            at: task.updated_at(),
                            results: task.report_count,
                            characters,
                        };
                        (ContentSelector::task(task.key.clone(), field), version)
                    };
                    if self.is_disclosure_open("task-brief")
                        && let Some(body) = task.body("brief")
                    {
                        wanted.push(step("brief", body.characters));
                    }
                    if let Some(report) = current_task_report(task) {
                        for field in ["summary", "evidence", "next"] {
                            wanted.extend(result_demand(report, field));
                        }
                        if self.is_disclosure_open("task-technical")
                            || self.is_disclosure_open("report-artifact")
                            || task.role() == "comparator"
                        {
                            wanted.extend(result_demand(report, "artifact"));
                        }
                    }
                    if self.is_disclosure_open("task-all-history") {
                        // No step announces the history's length.
                        wanted.push(step("reports", 0));
                    }
                    for report in task_history_reports(snapshot, task) {
                        if !self.is_disclosure_open(&format!("history-report-{}", report.id)) {
                            continue;
                        }
                        for field in ["summary", "evidence", "next"] {
                            wanted.extend(result_demand(report, field));
                        }
                        if self.is_disclosure_open(&format!("report-artifact-{}", report.id)) {
                            wanted.extend(result_demand(report, "artifact"));
                        }
                    }
                }
            }
            ReaderTarget::Playbook { .. } => {}
        }
        wanted
            .into_iter()
            .map(|(selector, version)| {
                let key = (project_id.to_owned(), mission_id.to_owned(), selector);
                (key, version)
            })
            .collect()
    }
    pub(super) fn on_goal_changed(
        &mut self,
        workspace: &str,
        session: &str,
        snapshot: &codenomad_client::session_goal::Snapshot,
    ) {
        self.coordinator_goal.changed(workspace, session, snapshot);
    }
}

/// A result is written once; one kept on its step keeps its ID and gets a new creation time.
fn result_demand(report: &Report, field: &str) -> Option<(ContentSelector, Version)> {
    // An empty list is `[]`.
    let empty = if matches!(field, "evidence" | "next") {
        2
    } else {
        0
    };
    let body = report.body(field).filter(|b| b.characters > empty)?;
    let version = Version {
        at: report.created_at,
        results: 0,
        characters: body.characters,
    };
    Some((ContentSelector::report(report.id.clone(), field), version))
}
