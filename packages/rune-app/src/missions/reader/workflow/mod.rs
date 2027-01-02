//! State container for the interactive `NodeGraph` workflow viewer, loop display mode, drawer
//! selection, and bounded background reads of inline-expanded sub-Missions.
pub(super) mod ask;
pub(super) mod drawer;
pub(in crate::missions::reader) mod export;
pub(super) mod labels;
pub(super) mod layout;
pub(super) mod scene;
pub(in crate::missions) mod step_edit;
#[cfg(test)]
mod tests;

use super::{
    super::detail::{CancelToken, Snapshot},
    current_task_report,
};
use crate::platform::{self, reads::Reads};
use codenomad_client::{
    Receiver, TryRecvError, Wake,
    backend::Backend,
    bounded,
    history::Result,
    missions::{MissionMap, Summary},
};
use rune_theme_codenomad::missions::{
    StatusTone,
    workflow::{WORKFLOW_METRICS, WorkflowGraphState, WorkflowNodeKind, WorkflowScene},
};
use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
};

pub(super) const MAX_SUB_MISSIONS: usize = 16;

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub(super) enum WorkflowViewMode {
    #[default]
    Collapsed,
    Expanded,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) enum WorkflowSelection {
    Root,
    Task {
        mission_id: String,
        task_key: String,
    },
    Loop {
        mission_id: String,
        stage: String,
    },
    SubMission {
        mission_id: String,
        step_key: String,
        child_id: Option<String>,
    },
}

struct SubMissionEntry {
    snapshot: Option<Snapshot>,
    flight: Option<(CancelToken, Receiver<Result<MissionMap>>)>,
    failed: bool,
    failed_revision: Option<u64>,
    attempted_revision: Option<u64>,
    force_refresh: bool,
    last_used: u64,
}

impl SubMissionEntry {
    fn cancel(&mut self) {
        if let Some((token, _)) = self.flight.take() {
            token.cancel();
        }
    }
}

pub(crate) struct WorkflowState {
    pub(super) graph: WorkflowGraphState,
    pub(super) mode: WorkflowViewMode,
    pub(super) selection: Option<WorkflowSelection>,
    pub(super) split_ratio: f32,
    pub(super) expanded_subs: HashSet<String>,
    sub_missions: HashMap<String, SubMissionEntry>,
    project_id: Option<String>,
    root_id: Option<String>,
    pub(super) cached_scene: WorkflowScene,
    pub(super) synced_sig: Option<u64>,
    pub(super) pending_fit: bool,
    pub(super) step_edit: step_edit::StepEditState,
    pub(super) ask: ask::CoordinatorAskState,
    pub(in crate::missions::reader) export: export::WorkflowExportState,
    sub_generation: u64,
    clock: u64,
    #[cfg(test)]
    pub(crate) scene_rebuilds: usize,
}

impl Default for WorkflowState {
    fn default() -> Self {
        Self {
            graph: WorkflowGraphState::new(),
            mode: WorkflowViewMode::Collapsed,
            selection: None,
            split_ratio: WORKFLOW_METRICS.default_split_ratio,
            expanded_subs: HashSet::new(),
            sub_missions: HashMap::new(),
            project_id: None,
            root_id: None,
            cached_scene: WorkflowScene::default(),
            synced_sig: None,
            pending_fit: true,
            step_edit: step_edit::StepEditState::default(),
            ask: ask::CoordinatorAskState::default(),
            export: export::WorkflowExportState::default(),
            sub_generation: 0,
            clock: 0,
            #[cfg(test)]
            scene_rebuilds: 0,
        }
    }
}

impl WorkflowState {
    pub(super) fn graph_mut(&mut self) -> &mut WorkflowGraphState {
        &mut self.graph
    }

    pub(super) fn is_composing(&self) -> bool {
        self.step_edit.is_composing() || self.ask.is_composing()
    }

    pub(super) fn take_auth_expired(&mut self) -> Option<Backend> {
        self.step_edit
            .take_auth_expired()
            .or_else(|| self.ask.take_auth_expired())
    }

    pub(super) fn poll_actions(&mut self) -> (bool, step_edit::StepEditEffect, Option<String>) {
        let (edit_changed, edit_effect) = self.step_edit.poll();
        let (ask_changed, ask_refresh) = self.ask.poll();
        let export_changed = self.export.poll();
        (
            edit_changed || ask_changed || export_changed,
            edit_effect,
            ask_refresh,
        )
    }

    pub(in crate::missions) fn invalidate_sub_mission(&mut self, mission_id: &str) {
        if let Some(entry) = self.sub_missions.get_mut(mission_id) {
            entry.failed = false;
            entry.failed_revision = None;
            entry.attempted_revision = None;
            entry.force_refresh = true;
            self.synced_sig = None;
        }
    }

    pub(in crate::missions) fn sub_snapshot(&self, mission_id: &str) -> Option<&Snapshot> {
        self.sub_missions
            .get(mission_id)
            .and_then(|entry| entry.snapshot.as_ref())
    }

    pub(in crate::missions) fn selected_task(&self) -> Option<(&str, &str)> {
        match self.selection.as_ref()? {
            WorkflowSelection::Task {
                mission_id,
                task_key,
            } => Some((mission_id.as_str(), task_key.as_str())),
            WorkflowSelection::SubMission {
                mission_id,
                step_key,
                ..
            } => Some((mission_id.as_str(), step_key.as_str())),
            WorkflowSelection::Root | WorkflowSelection::Loop { .. } => None,
        }
    }

    fn selected_step_id(&self) -> Option<String> {
        let (mission_id, key) = self.selected_task()?;
        if self.root_id.as_deref() == Some(mission_id) {
            Some(scene::step_node_id("", key))
        } else {
            Some(format!("sub:{mission_id}:step:{key}"))
        }
    }

    fn update_loop_row_selection(&mut self) {
        let target = self.selected_step_id();
        for node in &mut self.cached_scene.nodes {
            if let WorkflowNodeKind::CollapsedLoop { rows, .. } = &mut node.kind {
                for row in rows {
                    row.selected = target.as_deref() == Some(row.step_id.as_str());
                }
            }
        }
    }

    pub(super) fn set_mode(&mut self, mode: WorkflowViewMode) {
        if self.mode != mode {
            self.mode = mode;
            self.export.on_scene_change();
            self.synced_sig = None;
        }
    }

    pub(super) fn set_split_ratio(&mut self, ratio: f32) {
        if ratio.is_finite() {
            self.split_ratio = ratio.clamp(0.2, 0.85);
        }
    }

    pub(super) fn set_selection(&mut self, selection: Option<WorkflowSelection>) {
        if self.selection != selection {
            self.step_edit.cancel();
            self.ask.on_selection_change();
        }
        self.selection = selection;
        self.update_loop_row_selection();
    }

    fn expand_child(&mut self, child_id: &str, root_id: &str) {
        if child_id == root_id
            || (!self.expanded_subs.contains(child_id)
                && self.expanded_subs.len() >= MAX_SUB_MISSIONS)
        {
            return;
        }
        self.expanded_subs.insert(child_id.to_owned());
        if let Some(entry) = self.sub_missions.get_mut(child_id) {
            entry.failed = false;
            entry.failed_revision = None;
            entry.attempted_revision = None;
        }
        self.synced_sig = None;
    }

    pub(super) fn set_sub_expanded(&mut self, child_id: &str, root_id: &str, expand: bool) -> bool {
        let closed = if expand {
            self.expand_child(child_id, root_id);
            false
        } else {
            self.remove_expanded_subtree(child_id, root_id)
        };
        self.synced_sig = None;
        closed
    }

    fn remove_expanded_subtree(&mut self, child_id: &str, root_id: &str) -> bool {
        let mut stack = vec![child_id.to_owned()];
        let mut removed = HashSet::new();
        while let Some(cur) = stack.pop() {
            if cur == root_id || !removed.insert(cur.clone()) {
                continue;
            }
            self.expanded_subs.remove(&cur);
            if let Some(entry) = self.sub_missions.get_mut(&cur) {
                entry.cancel();
            }
            if let Some(snap) = self.sub_snapshot(&cur) {
                for task in snap.tasks.iter() {
                    if let Some(grandchild) = task.child_mission_id()
                        && self.expanded_subs.contains(grandchild)
                    {
                        stack.push(grandchild.to_owned());
                    }
                }
            }
        }
        let close = matches!(
            &self.selection,
            Some(
                WorkflowSelection::Task { mission_id, .. }
                    | WorkflowSelection::Loop { mission_id, .. }
                    | WorkflowSelection::SubMission { mission_id, .. }
            ) if removed.contains(mission_id)
        );
        if close {
            self.close_drawer();
        }
        close
    }

    pub(super) fn close_drawer(&mut self) {
        self.selection = None;
        self.step_edit.cancel();
        self.ask.on_selection_change();
        self.graph.select_node(None);
        self.update_loop_row_selection();
    }

    pub(super) fn reset_for_mission(&mut self) {
        self.cancel_flights();
        self.selection = None;
        self.step_edit.reset();
        self.ask.reset();
        self.export.reset();
        self.expanded_subs.clear();
        self.root_id = None;
        self.graph.select_node(None);
        self.synced_sig = None;
        self.pending_fit = true;
    }

    pub(super) fn cancel_flights(&mut self) {
        for entry in self.sub_missions.values_mut() {
            entry.cancel();
        }
    }

    /// Returns `Some(true)` if the rendered node is currently an expanded `SubMissionGroup`,
    /// `Some(false)` if it is an expandable `SubMissionCard`, or `None` if it cannot toggle inline.
    pub(super) fn node_expand_state(&self, node_id: &str) -> Option<bool> {
        let node = self.cached_scene.nodes.iter().find(|n| n.id == node_id)?;
        match &node.kind {
            WorkflowNodeKind::SubMissionGroup { .. } => Some(true),
            WorkflowNodeKind::SubMissionCard { expand_label, .. } if !expand_label.is_empty() => {
                Some(false)
            }
            _ => None,
        }
    }

    pub(super) fn expand_sub_mission(&mut self, node_id: &str, root_snapshot: &Snapshot) {
        if self.node_expand_state(node_id) != Some(false) {
            return;
        }
        if let Some(child_id) = self.child_mission_for_node(node_id, root_snapshot) {
            self.export.on_scene_change();
            self.expand_child(&child_id, &root_snapshot.header.root.id);
        }
    }

    pub(super) fn collapse_sub_mission(&mut self, node_id: &str, root_snapshot: &Snapshot) -> bool {
        if let Some(child_id) = self.child_mission_for_node(node_id, root_snapshot) {
            let closed = self.remove_expanded_subtree(&child_id, &root_snapshot.header.root.id);
            self.export.on_scene_change();
            self.synced_sig = None;
            closed
        } else {
            false
        }
    }

    pub(super) fn child_mission_for_node(
        &self,
        node_id: &str,
        root_snapshot: &Snapshot,
    ) -> Option<String> {
        let (mid, rest) = self.resolve_scope(node_id, root_snapshot);
        let key = rest.strip_prefix("step:")?;
        let snap = self.snapshot_for(mid, root_snapshot)?;
        snap.tasks
            .find_by_key(key)?
            .child_mission_id()
            .map(str::to_owned)
    }

    pub(super) fn activate_step_id(&mut self, step_id: &str, root_snapshot: &Snapshot) -> bool {
        let (mid, rest) = self.resolve_scope(step_id, root_snapshot);
        let Some(key) = rest.strip_prefix("step:") else {
            return false;
        };
        let Some(snap) = self.snapshot_for(mid, root_snapshot) else {
            return false;
        };
        let Some(task) = snap.tasks.find_by_key(key) else {
            return false;
        };
        let mission_id = mid.to_owned();
        let task_key = task.key.clone();
        let next = if task.is_sub_mission() {
            Some(WorkflowSelection::SubMission {
                mission_id,
                step_key: task_key,
                child_id: task.child_mission_id().map(str::to_owned),
            })
        } else {
            Some(WorkflowSelection::Task {
                mission_id,
                task_key,
            })
        };
        self.graph.select_node(None);
        let changed = self.selection != next;
        if changed {
            self.step_edit.cancel();
            self.ask.on_selection_change();
        }
        self.selection = next;
        self.update_loop_row_selection();
        changed
    }

    pub(super) fn select_node_id(&mut self, id: Option<String>, root_snapshot: &Snapshot) -> bool {
        let Some(node_id) = id else {
            let changed = self.selection.is_some();
            if changed {
                self.step_edit.cancel();
                self.ask.on_selection_change();
            }
            self.selection = None;
            self.update_loop_row_selection();
            return changed;
        };
        let prev = self.selection.clone();
        if node_id == "root" {
            if prev.as_ref() != Some(&WorkflowSelection::Root) {
                self.step_edit.cancel();
                self.ask.on_selection_change();
            }
            self.selection = Some(WorkflowSelection::Root);
            self.update_loop_row_selection();
            return self.selection != prev;
        }
        let (mid, rest) = self.resolve_scope(&node_id, root_snapshot);
        let Some(snap) = self.snapshot_for(mid, root_snapshot) else {
            return false;
        };
        if let Some(stage) = rest.strip_prefix("loop:") {
            self.selection = Some(WorkflowSelection::Loop {
                mission_id: mid.to_owned(),
                stage: stage.to_owned(),
            });
            self.update_loop_row_selection();
        } else if let Some(key) = rest.strip_prefix("step:")
            && let Some(task) = snap.tasks.find_by_key(key)
        {
            self.selection = if task.is_sub_mission() {
                Some(WorkflowSelection::SubMission {
                    mission_id: mid.to_owned(),
                    step_key: task.key.clone(),
                    child_id: task.child_mission_id().map(str::to_owned),
                })
            } else {
                Some(WorkflowSelection::Task {
                    mission_id: mid.to_owned(),
                    task_key: task.key.clone(),
                })
            };
            self.update_loop_row_selection();
        }
        let changed = self.selection != prev;
        if changed {
            self.step_edit.cancel();
            self.ask.on_selection_change();
        }
        changed
    }

    pub(super) fn resolve_scope<'a>(
        &self,
        node_id: &'a str,
        root_snapshot: &'a Snapshot,
    ) -> (&'a str, &'a str) {
        if let Some(after_sub) = node_id.strip_prefix("sub:")
            && let Some((cid, rest)) = after_sub.split_once(':')
        {
            return (cid, rest);
        }
        (root_snapshot.header.root.id.as_str(), node_id)
    }

    fn snapshot_for<'a>(&'a self, mid: &str, root: &'a Snapshot) -> Option<&'a Snapshot> {
        if mid == root.header.root.id {
            Some(root)
        } else {
            self.sub_snapshot(mid)
        }
    }

    pub(super) fn poll_sub_missions(
        &mut self,
        backend: &Backend,
        project_id: Option<&str>,
        summaries: &[Summary],
        reads: &Reads,
        wake: &Wake,
    ) -> bool {
        let mut changed = false;
        if self.project_id.as_deref() != project_id {
            let switched = self.project_id.is_some();
            self.project_id = project_id.map(str::to_owned);
            if switched {
                self.cancel_flights();
                self.sub_missions.clear();
                self.expanded_subs.clear();
                self.step_edit.reset();
                self.ask.reset();
                self.export.reset();
                self.close_drawer();
                self.sub_generation = self.sub_generation.wrapping_add(1);
                self.synced_sig = None;
                changed = true;
            }
        }
        let mut finished = Vec::new();
        for (id, entry) in &mut self.sub_missions {
            let Some((_, rx)) = &entry.flight else {
                continue;
            };
            match rx.try_recv() {
                Ok(res) => {
                    entry.flight = None;
                    finished.push((id.clone(), Some(res)));
                }
                Err(TryRecvError::Closed) => {
                    entry.flight = None;
                    finished.push((id.clone(), None));
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        for (id, res) in finished {
            self.clock += 1;
            let expected_rev = summaries.iter().find(|r| r.id == id).map(|r| r.revision);
            if let Some(entry) = self.sub_missions.get_mut(&id) {
                entry.last_used = self.clock;
                match res {
                    Some(Ok(map)) => {
                        let rev = map.header.root.revision;
                        entry.failed = false;
                        entry.failed_revision = None;
                        entry.attempted_revision = Some(expected_rev.unwrap_or(rev).max(rev));
                        entry.snapshot = Some(Snapshot::new(map));
                    }
                    Some(Err(_)) | None => {
                        entry.failed = true;
                        entry.failed_revision = expected_rev;
                        entry.attempted_revision = expected_rev;
                    }
                }
                self.sub_generation = self.sub_generation.wrapping_add(1);
                self.synced_sig = None;
                changed = true;
            }
        }

        let Some(project) = project_id else {
            return changed;
        };
        let to_fetch: Vec<String> = self
            .expanded_subs
            .iter()
            .filter(|id| {
                let target_rev = summaries.iter().find(|r| &r.id == *id).map(|r| r.revision);
                match self.sub_missions.get(*id) {
                    None => true,
                    Some(entry) if entry.flight.is_some() => false,
                    Some(entry) => {
                        let stale_snap =
                            match (entry.attempted_revision, &entry.snapshot, target_rev) {
                                (_, None, _) => false,
                                (Some(tried), Some(_), Some(rev)) => rev > tried,
                                (None, Some(snap), Some(rev)) => snap.header.root.revision < rev,
                                (_, Some(_), None) => false,
                            };
                        let retry_failed = entry.failed
                            && match (entry.failed_revision, target_rev) {
                                (None, Some(_)) => true,
                                (Some(failed), Some(rev)) => rev > failed,
                                _ => false,
                            };
                        stale_snap
                            || retry_failed
                            || entry.force_refresh
                            || (entry.snapshot.is_none() && !entry.failed)
                    }
                }
            })
            .cloned()
            .collect();

        for cid in to_fetch {
            self.evict_if_full(&cid);
            if !self.sub_missions.contains_key(&cid) && self.sub_missions.len() >= MAX_SUB_MISSIONS
            {
                continue;
            }
            self.clock += 1;
            let (token, signal) = CancelToken::new();
            let (tx, rx) = bounded(1);
            let entry = self
                .sub_missions
                .entry(cid.clone())
                .or_insert_with(|| SubMissionEntry {
                    snapshot: None,
                    flight: None,
                    failed: false,
                    failed_revision: None,
                    attempted_revision: None,
                    force_refresh: false,
                    last_used: self.clock,
                });
            entry.force_refresh = false;
            entry.last_used = self.clock;
            entry.flight = Some((token, rx));
            let backend = backend.clone();
            let reads = reads.clone();
            let wake = wake.clone();
            let project = project.to_owned();
            platform::spawn(async move {
                let res = signal
                    .with_background(&reads, backend.mission_map(&project, &cid))
                    .await;
                if let Some(res) = res
                    && !signal.is_cancelled()
                    && tx.send(res).await.is_ok()
                {
                    wake();
                }
            });
            self.sub_generation = self.sub_generation.wrapping_add(1);
            self.synced_sig = None;
            changed = true;
        }
        changed
    }

    fn evict_if_full(&mut self, keep_id: &str) {
        if self.sub_missions.len() < MAX_SUB_MISSIONS || self.sub_missions.contains_key(keep_id) {
            return;
        }
        let victim = self
            .sub_missions
            .iter()
            .filter(|(id, _)| !self.expanded_subs.contains(*id))
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(id, _)| id.clone());
        if let Some(id) = victim
            && let Some(mut old) = self.sub_missions.remove(&id)
        {
            old.cancel();
        }
    }

    pub(in crate::missions) fn sync_scene(
        &mut self,
        snapshot: &Snapshot,
        summaries: &[Summary],
        asked: &HashSet<String>,
        lang: &str,
        root_status: (String, StatusTone),
    ) {
        let sig = self.compute_sig(snapshot, summaries, asked, lang, &root_status);
        if self.synced_sig == Some(sig) {
            return;
        }
        let views: HashMap<String, scene::SubSnapshotView<'_>> = self
            .sub_missions
            .iter()
            .map(|(id, entry)| {
                (
                    id.clone(),
                    scene::SubSnapshotView {
                        snapshot: entry.snapshot.as_ref(),
                        failed: entry.failed,
                    },
                )
            })
            .collect();
        self.cached_scene = scene::build_scene(
            snapshot,
            summaries,
            &views,
            &self.expanded_subs,
            self.mode,
            self.selection.as_ref(),
            asked,
            root_status,
            lang,
        );
        self.root_id = Some(snapshot.header.root.id.clone());
        #[cfg(test)]
        {
            self.scene_rebuilds += 1;
        }
        self.graph.sync_scene(&self.cached_scene);
        self.synced_sig = Some(sig);
    }

    fn compute_sig(
        &self,
        snapshot: &Snapshot,
        summaries: &[Summary],
        asked: &HashSet<String>,
        lang: &str,
        root_status: &(String, StatusTone),
    ) -> u64 {
        let mut h = DefaultHasher::new();
        snapshot.header.root.id.hash(&mut h);
        snapshot.header.root.revision.hash(&mut h);
        snapshot.header.root.title.hash(&mut h);
        snapshot.header.root.excerpt.hash(&mut h);
        std::mem::discriminant(&snapshot.header.root.template()).hash(&mut h);
        snapshot
            .header
            .root
            .plan_note()
            .map(|n| (n.plan, n.reason.as_str()))
            .hash(&mut h);
        snapshot.through.to_bits().hash(&mut h);
        self.mode.hash(&mut h);
        self.sub_generation.hash(&mut h);
        lang.hash(&mut h);
        root_status.0.hash(&mut h);
        std::mem::discriminant(&root_status.1).hash(&mut h);
        if let Some(row) = summaries.iter().find(|r| r.id == snapshot.header.root.id) {
            row.title.hash(&mut h);
            row.objective.hash(&mut h);
        }
        let hash_summary = |h: &mut DefaultHasher, row: &Summary| {
            row.revision.hash(h);
            row.task_count.hash(h);
            row.title.hash(h);
            row.objective.hash(h);
            std::mem::discriminant(&row.status).hash(h);
            row.run_state.as_ref().map(std::mem::discriminant).hash(h);
        };
        for task in snapshot.tasks.iter() {
            task.id.hash(&mut h);
            task.key.hash(&mut h);
            task.title.hash(&mut h);
            task.order.hash(&mut h);
            task.is_sub_mission().hash(&mut h);
            task.updated_at().hash(&mut h);
            std::mem::discriminant(&task.status).hash(&mut h);
            task.blocked_by.hash(&mut h);
            task.child_mission_id().hash(&mut h);
            task.role().hash(&mut h);
            task.profile().is_some().hash(&mut h);
            if let Some(p) = task.profile() {
                p.agent.hash(&mut h);
                p.model.is_some().hash(&mut h);
                if let Some(m) = p.model.as_ref() {
                    m.provider_id.hash(&mut h);
                    m.id.hash(&mut h);
                    m.variant.hash(&mut h);
                }
            }
            task.retired().hash(&mut h);
            task.round().hash(&mut h);
            task.stage().hash(&mut h);
            task.verdict().hash(&mut h);
            current_task_report(task)
                .map(|r| (r.verdict(), r.excerpt()))
                .hash(&mut h);
            asked.contains(&task.id).hash(&mut h);
            if let Some(cid) = task.child_mission_id()
                && let Some(row) = summaries.iter().find(|r| r.id == cid)
            {
                hash_summary(&mut h, row);
            }
        }
        let mut expanded: Vec<&str> = self.expanded_subs.iter().map(String::as_str).collect();
        expanded.sort_unstable();
        for id in expanded {
            id.hash(&mut h);
            if let Some(row) = summaries.iter().find(|r| r.id == id) {
                hash_summary(&mut h, row);
            }
            if let Some(sub_snap) = self.sub_snapshot(id) {
                for task in sub_snap.tasks.iter() {
                    if let Some(grandchild_id) = task.child_mission_id()
                        && let Some(row) = summaries.iter().find(|r| r.id == grandchild_id)
                    {
                        hash_summary(&mut h, row);
                    }
                }
            }
        }
        h.finish()
    }
}
