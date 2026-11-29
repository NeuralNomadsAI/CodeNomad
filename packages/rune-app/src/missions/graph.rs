//! Pure topological task dependency graph (`mission-task-order.ts` / `mission-graph.tsx` parity)
//! and cached per-row left dependency rail layout for `TaskRows`.
#[cfg(test)]
use super::task_rows::TaskRows;
use crate::strings::t;
use codenomad_client::missions::{ActorState, Task, TaskStatus};
use rune_theme_codenomad::{
    catalogue,
    missions::{
        self as mtheme, FIRST_LANE, Glyph, LANE_MARGIN, LANE_STEP, MISSION_GRAPH_WIDTH, RailLane,
        RailVertical, RowRail, StatusTone,
    },
};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

/// Upper bound on tasks laid out in a single topological graph pass.
#[cfg(test)]
pub(super) const MAX_GRAPH_TASKS: usize = 512;
/// Upper bound on parallel left-rail lanes so narrow viewports keep task title room.
pub(super) const MAX_RAIL_LANES: usize = 12;
/// Maximum inline dependency titles listed per task row before summarizing the remainder.
pub(super) const MAX_INLINE_DEPENDENCIES: usize = 3;

/// Visual state classification matching `missionTaskState` / `missionTaskRowState` in Solid.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum GraphNodeState {
    Done,
    Active,
    Input,
    Assigned,
    Ready,
    Waiting,
    Blocked,
    Failed,
    Retired,
}

impl GraphNodeState {
    pub(super) fn meta(self) -> (&'static str, &'static Glyph, StatusTone) {
        match self {
            Self::Done => (
                t("missionsPanel.task.done"),
                &mtheme::CHECK,
                StatusTone::Completed,
            ),
            Self::Active => (
                t("missionsPanel.task.active"),
                &mtheme::CIRCLE_DOT,
                StatusTone::Running,
            ),
            Self::Input => (
                t("missionsPanel.task.input"),
                &mtheme::MESSAGE_CIRCLE_QUESTION,
                StatusTone::Blocked,
            ),
            Self::Assigned => (
                t("missionsPanel.task.assigned"),
                &mtheme::CIRCLE,
                StatusTone::Paused,
            ),
            Self::Ready => (
                t("missionsPanel.task.ready"),
                &mtheme::CIRCLE,
                StatusTone::Prepared,
            ),
            Self::Waiting => (
                t("missionsPanel.task.waiting"),
                &mtheme::CLOCK,
                StatusTone::Neutral,
            ),
            Self::Blocked => (
                t("missionsPanel.task.blocked"),
                &mtheme::ALERT_TRIANGLE,
                StatusTone::Blocked,
            ),
            Self::Failed => (
                t("missionsPanel.task.failed"),
                &mtheme::X_CIRCLE,
                StatusTone::Failed,
            ),
            Self::Retired => (
                t("missionsPanel.task.retired"),
                &mtheme::SLASH_CIRCLE,
                StatusTone::Idle,
            ),
        }
    }

    #[cfg(test)]
    pub(super) fn is_frontier(self) -> bool {
        matches!(
            self,
            Self::Active | Self::Input | Self::Assigned | Self::Ready
        )
    }
}

/// Mirror `missionTaskState` in `packages/ui/src/components/mission-task-tree.tsx`.
pub(super) fn classify_node_state(
    task: &Task,
    observed_activity: Option<ActorState>,
) -> GraphNodeState {
    if task.status == TaskStatus::Completed {
        return GraphNodeState::Done;
    }
    if task.status == TaskStatus::Withdrawn || task.replaced_by_task_key().is_some() {
        return GraphNodeState::Retired;
    }
    if task.status == TaskStatus::Failed {
        return GraphNodeState::Failed;
    }
    if matches!(
        observed_activity,
        Some(ActorState::Form | ActorState::Permission)
    ) {
        return GraphNodeState::Input;
    }
    if task.status == TaskStatus::NeedsInput {
        return GraphNodeState::Blocked;
    }
    if task.status == TaskStatus::Blocked {
        return GraphNodeState::Waiting;
    }
    if matches!(
        observed_activity,
        Some(ActorState::Running | ActorState::Background)
    ) {
        return GraphNodeState::Active;
    }
    if matches!(task.status, TaskStatus::Dispatching | TaskStatus::Queued) {
        return GraphNodeState::Assigned;
    }
    GraphNodeState::Ready
}

/// Resolve the observed native activity for a task's own non-coordinator actor.
pub(super) fn task_actor_activity(
    task: &Task,
    coordinator_session_id: &str,
    activities: Option<&HashMap<String, ActorState>>,
) -> Option<ActorState> {
    let session_id = task
        .actor_session_id()
        .filter(|id| *id != coordinator_session_id)?;
    activities?
        .get(session_id)
        .copied()
        .filter(|state| *state != ActorState::Unknown)
}

/// Directed dependency edge (`from_key` blocks `to_key`) inside the loaded task window.
#[cfg(test)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct GraphEdge {
    pub from_key: String,
    pub to_key: String,
    pub from_stage: usize,
    pub to_stage: usize,
}

/// One node in a topological stage of a Mission's task graph.
#[cfg(test)]
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(super) struct GraphNode {
    pub task_id: String,
    pub task_key: String,
    pub stage: usize,
    pub state: GraphNodeState,
    pub frontier: bool,
    pub in_cycle: bool,
    pub blocked_by_keys: Vec<String>,
    pub unblocks_keys: Vec<String>,
    pub omitted_dependencies: usize,
    pub omitted_dependents: usize,
}

/// One topological layer (round) of independent tasks.
#[cfg(test)]
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(super) struct GraphStage {
    pub index: usize,
    pub is_cycle_fallback: bool,
    pub nodes: Vec<GraphNode>,
}

/// Pure, bounded topological graph built from a Mission's loaded `TaskRows`.
#[cfg(test)]
#[derive(Clone, Debug, Default)]
pub(super) struct TaskGraph {
    pub stages: Vec<GraphStage>,
    pub edges: Vec<GraphEdge>,
    pub ordered_keys: Vec<String>,
    pub has_cycles: bool,
    pub truncated: bool,
}

/// Cached per-row left dependency rail matching `packages/ui/src/components/mission-graph.tsx`.
#[derive(Clone, Debug, Default)]
pub(super) struct RailLayout {
    pub linked: bool,
    #[cfg(test)]
    pub lane_count: usize,
    #[cfg(test)]
    pub width: f32,
    #[cfg(test)]
    pub has_cycles: bool,
    rows: Vec<RowRail>,
    omitted: Vec<(usize, usize)>,
}

impl RailLayout {
    pub(super) fn row(&self, index: usize) -> Option<&RowRail> {
        self.linked.then(|| self.rows.get(index)).flatten()
    }

    pub(super) fn omitted_counts(&self, index: usize) -> (usize, usize) {
        self.omitted.get(index).copied().unwrap_or((0, 0))
    }
}

/// Format Solid's exact 10-locale omitted dependencies/dependents summary (`mission-task-tree.tsx`).
pub(super) fn omitted_text(
    lang: &str,
    omitted_dependencies: usize,
    omitted_dependents: usize,
) -> Option<String> {
    let mut parts = Vec::new();
    if omitted_dependencies > 0 {
        let count = omitted_dependencies.to_string();
        let key = if omitted_dependencies == 1 {
            "missionsPanel.task.omittedDependencies.one"
        } else {
            "missionsPanel.task.omittedDependencies.other"
        };
        parts.push(catalogue::format(lang, key, &[("count", &count)]));
    }
    if omitted_dependents > 0 {
        let count = omitted_dependents.to_string();
        let key = if omitted_dependents == 1 {
            "missionsPanel.task.omittedDependents.one"
        } else {
            "missionsPanel.task.omittedDependents.other"
        };
        parts.push(catalogue::format(lang, key, &[("count", &count)]));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Iterative Tarjan SCC in O(V + E): marks only true cycle members (SCC size > 1) and self-loops,
/// never innocent downstream acyclic tasks.
fn cycle_members(out_deps: &[Vec<usize>], self_loop: &[bool]) -> Vec<bool> {
    let n = out_deps.len();
    let mut index = vec![usize::MAX; n];
    let mut lowlink = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut scc_stack = Vec::new();
    let mut call_stack: Vec<(usize, usize)> = Vec::new();
    let mut in_cycle = self_loop.to_vec();
    let mut next_index = 0usize;

    for start in 0..n {
        if index[start] != usize::MAX {
            continue;
        }
        index[start] = next_index;
        lowlink[start] = next_index;
        next_index += 1;
        scc_stack.push(start);
        on_stack[start] = true;
        call_stack.push((start, 0));

        while let Some((v, edge_pos)) = call_stack.last_mut() {
            let v = *v;
            if *edge_pos < out_deps[v].len() {
                let w = out_deps[v][*edge_pos];
                *edge_pos += 1;
                if index[w] == usize::MAX {
                    index[w] = next_index;
                    lowlink[w] = next_index;
                    next_index += 1;
                    scc_stack.push(w);
                    on_stack[w] = true;
                    call_stack.push((w, 0));
                } else if on_stack[w] {
                    lowlink[v] = lowlink[v].min(index[w]);
                }
            } else {
                call_stack.pop();
                if lowlink[v] == index[v] {
                    let mut members = Vec::new();
                    while let Some(w) = scc_stack.pop() {
                        on_stack[w] = false;
                        members.push(w);
                        if w == v {
                            break;
                        }
                    }
                    if members.len() > 1 {
                        for member in members {
                            in_cycle[member] = true;
                        }
                    }
                }
                if let Some((parent, _)) = call_stack.last() {
                    lowlink[*parent] = lowlink[*parent].min(lowlink[v]);
                }
            }
        }
    }
    in_cycle
}

/// Build the cached `mission-graph.tsx` left dependency rail layout in O(V + E) for all loaded rows.
pub(super) fn build_rail_layout(rows: &[Rc<Task>], keys: &HashMap<String, usize>) -> RailLayout {
    let n = rows.len();
    if n == 0 {
        return RailLayout::default();
    }

    let mut out_deps: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut self_loop = vec![false; n];
    let mut omitted_deps = vec![0usize; n];
    let mut edge_count = 0usize;

    for (to_idx, task) in rows.iter().enumerate() {
        let mut seen = HashSet::new();
        for dep_key in &task.blocked_by {
            if !seen.insert(dep_key.as_str()) {
                continue;
            }
            match keys.get(dep_key.as_str()).copied() {
                Some(from_idx) if from_idx == to_idx => {
                    self_loop[to_idx] = true;
                }
                Some(from_idx) => {
                    out_deps[from_idx].push(to_idx);
                    edge_count += 1;
                }
                None => {
                    omitted_deps[to_idx] += 1;
                }
            }
        }
    }

    let mut omitted = Vec::with_capacity(n);
    let mut any_omitted = false;
    for i in 0..n {
        let shown_dependents = out_deps[i].len() + usize::from(self_loop[i]);
        let missing_dependents = (rows[i].dependents() as usize).saturating_sub(shown_dependents);
        if omitted_deps[i] > 0 || missing_dependents > 0 {
            any_omitted = true;
        }
        omitted.push((omitted_deps[i], missing_dependents));
    }

    let linked = edge_count > 0 || any_omitted;
    if !linked {
        return RailLayout {
            linked: false,
            omitted,
            ..RailLayout::default()
        };
    }

    let in_cycle = cycle_members(&out_deps, &self_loop);
    #[cfg(test)]
    let has_cycles = in_cycle.iter().any(|&flag| flag);

    // Greedy lane allocation mirroring `mission-graph.tsx:80-96`:
    // A lane ending at `source_row` is immediately reusable so chains stay on one straight rail.
    let mut lane_ends: Vec<usize> = Vec::new();
    let mut source_lane: Vec<Option<usize>> = vec![None; n];
    let mut spans: Vec<(usize, usize, usize, bool)> = Vec::new();

    for from_idx in 0..n {
        if out_deps[from_idx].is_empty() {
            continue;
        }
        let min_target = out_deps[from_idx].iter().copied().min().unwrap_or(from_idx);
        let max_target = out_deps[from_idx].iter().copied().max().unwrap_or(from_idx);
        let span_start = from_idx.min(min_target);
        let span_end = from_idx.max(max_target);
        let lane = if let Some(free) = lane_ends.iter().position(|&end| end <= span_start) {
            lane_ends[free] = span_end;
            free
        } else if lane_ends.len() < MAX_RAIL_LANES {
            let next = lane_ends.len();
            lane_ends.push(span_end);
            next
        } else {
            let reuse = lane_ends
                .iter()
                .enumerate()
                .min_by_key(|&(_, end)| *end)
                .map_or(0, |(idx, _)| idx);
            lane_ends[reuse] = lane_ends[reuse].max(span_end);
            reuse
        };
        source_lane[from_idx] = Some(lane);
        let cycle_edge =
            in_cycle[from_idx] && out_deps[from_idx].iter().any(|&target| in_cycle[target]);
        spans.push((span_start, span_end, lane, cycle_edge));
    }

    let lane_count = lane_ends.len();
    let width = if lane_count == 0 {
        MISSION_GRAPH_WIDTH
    } else {
        (FIRST_LANE + (lane_count.saturating_sub(1) as f32) * LANE_STEP + LANE_MARGIN)
            .max(MISSION_GRAPH_WIDTH)
    };

    // Per-row lane state and horizontal arm assembly.
    let mut row_lanes: Vec<Vec<Option<(RailVertical, bool)>>> = vec![vec![None; lane_count]; n];
    let mut row_arm: Vec<Option<(f32, bool)>> = vec![None; n];

    for (span_start, span_end, lane, cycle) in spans {
        for (row_idx, slots) in row_lanes
            .iter_mut()
            .enumerate()
            .take(span_end + 1)
            .skip(span_start)
        {
            let kind = if row_idx == span_start {
                RailVertical::AnchorToBottom
            } else if row_idx == span_end {
                RailVertical::TopToAnchor
            } else {
                RailVertical::Through
            };
            slots[lane] = Some(match slots[lane] {
                None => (kind, cycle),
                Some((prev_kind, prev_cycle)) => {
                    (merge_vertical(prev_kind, kind), prev_cycle || cycle)
                }
            });
        }
    }

    for from_idx in 0..n {
        let Some(lane) = source_lane[from_idx] else {
            continue;
        };
        let lx = lane_x(lane);
        let src_cycle = in_cycle[from_idx];
        record_arm(
            &mut row_arm[from_idx],
            lx,
            src_cycle && out_deps[from_idx].iter().any(|&t| in_cycle[t]),
        );
        for &to_idx in &out_deps[from_idx] {
            record_arm(&mut row_arm[to_idx], lx, src_cycle && in_cycle[to_idx]);
        }
    }

    let mut per_row = Vec::with_capacity(n);
    for i in 0..n {
        let lanes = row_lanes[i]
            .iter()
            .enumerate()
            .filter_map(|(lane, slot)| {
                let (span, cycle) = (*slot)?;
                Some(RailLane {
                    x: lane_x(lane),
                    span,
                    cycle,
                })
            })
            .collect();
        let (omitted_up, omitted_down) = omitted[i];
        per_row.push(RowRail {
            width,
            lanes,
            horizontal_from: row_arm[i],
            omitted_up: omitted_up > 0,
            omitted_down: omitted_down > 0,
        });
    }

    RailLayout {
        linked: true,
        #[cfg(test)]
        lane_count,
        #[cfg(test)]
        width,
        #[cfg(test)]
        has_cycles,
        rows: per_row,
        omitted,
    }
}

fn lane_x(lane: usize) -> f32 {
    FIRST_LANE + (lane as f32) * LANE_STEP
}

fn merge_vertical(a: RailVertical, b: RailVertical) -> RailVertical {
    if a == b { a } else { RailVertical::Through }
}

fn record_arm(slot: &mut Option<(f32, bool)>, x: f32, cycle: bool) {
    match slot {
        None => *slot = Some((x, cycle)),
        Some((prev_x, prev_cycle)) => {
            if x < *prev_x {
                *prev_x = x;
            }
            *prev_cycle = *prev_cycle || cycle;
        }
    }
}

/// Build a bounded multi-level topological DAG from `TaskRows`.
///
/// Mirrors `missionTaskOrder` (`packages/server/src/missions/mission-task-order.ts`):
/// - Deduplicates tasks by `key` and edges by `(from, to)`.
/// - Assigns stages via bounded round-by-round Kahn layering, sorting each stage deterministically
///   by `(task.order, task.key)`.
/// - Uses iterative Tarjan SCC so only genuine cycle members and self-loops are marked `in_cycle`.
/// - Terminates defensively on cycles or self-loops by placing unlayered tasks in a final stage.
#[cfg(test)]
pub(super) fn build_graph(
    tasks: &TaskRows,
    coordinator_session_id: &str,
    activities: Option<&HashMap<String, ActorState>>,
) -> TaskGraph {
    let mut source: Vec<&Task> = Vec::new();
    let mut index_by_key: HashMap<&str, usize> = HashMap::new();
    let mut truncated = false;

    for task in tasks.iter() {
        if index_by_key.contains_key(task.key.as_str()) {
            continue;
        }
        if source.len() >= MAX_GRAPH_TASKS {
            truncated = true;
            break;
        }
        let idx = source.len();
        index_by_key.insert(task.key.as_str(), idx);
        source.push(task);
    }

    let n = source.len();
    if n == 0 {
        return TaskGraph::default();
    }

    let mut in_deps: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut out_deps: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut in_degree: Vec<usize> = vec![0; n];
    let mut omitted_dependencies: Vec<usize> = vec![0; n];
    let mut self_loop: Vec<bool> = vec![false; n];

    for (idx, task) in source.iter().enumerate() {
        let mut seen_dep: HashSet<&str> = HashSet::new();
        for dep_key in &task.blocked_by {
            if !seen_dep.insert(dep_key.as_str()) {
                continue;
            }
            match index_by_key.get(dep_key.as_str()).copied() {
                Some(dep_idx) if dep_idx == idx => {
                    self_loop[idx] = true;
                }
                Some(dep_idx) => {
                    in_deps[idx].push(dep_idx);
                    out_deps[dep_idx].push(idx);
                    in_degree[idx] += 1;
                }
                None => {
                    omitted_dependencies[idx] += 1;
                }
            }
        }
    }

    let in_cycle = cycle_members(&out_deps, &self_loop);
    let has_cycles = in_cycle.iter().any(|&flag| flag);

    // Round-by-round Kahn layering (bounded to at most `n` rounds).
    let mut remaining = in_degree.clone();
    let mut layer_of: Vec<Option<usize>> = vec![None; n];
    let mut current: Vec<usize> = (0..n)
        .filter(|&i| remaining[i] == 0 && !self_loop[i])
        .collect();
    sort_indices(&mut current, &source);

    let mut next_layer = 0usize;
    while !current.is_empty() && next_layer < n {
        let mut upcoming: Vec<usize> = Vec::new();
        for &idx in &current {
            layer_of[idx] = Some(next_layer);
        }
        for &idx in &current {
            for &dep_idx in &out_deps[idx] {
                if layer_of[dep_idx].is_some() || self_loop[dep_idx] {
                    continue;
                }
                remaining[dep_idx] = remaining[dep_idx].saturating_sub(1);
                if remaining[dep_idx] == 0 {
                    upcoming.push(dep_idx);
                }
            }
        }
        sort_indices(&mut upcoming, &source);
        current = upcoming;
        next_layer += 1;
    }

    // Defensive fallback stage for cyclic or cycle-blocked tasks.
    let mut fallback: Vec<usize> = (0..n).filter(|&i| layer_of[i].is_none()).collect();
    sort_indices(&mut fallback, &source);
    let cycle_stage = (!fallback.is_empty()).then_some(next_layer);
    if let Some(stage_idx) = cycle_stage {
        for &idx in &fallback {
            layer_of[idx] = Some(stage_idx);
        }
    }

    let stage_count = cycle_stage.map_or(next_layer, |idx| idx + 1);
    let mut stage_buckets: Vec<Vec<usize>> = vec![Vec::new(); stage_count];
    for (idx, layer) in layer_of.iter().enumerate() {
        let stage = layer.unwrap_or(stage_count.saturating_sub(1));
        stage_buckets[stage].push(idx);
    }
    for bucket in &mut stage_buckets {
        sort_indices(bucket, &source);
    }

    let mut ordered_keys = Vec::with_capacity(n);
    let mut stages = Vec::with_capacity(stage_count);

    for (stage_index, bucket) in stage_buckets.into_iter().enumerate() {
        if bucket.is_empty() {
            continue;
        }
        let mut nodes = Vec::with_capacity(bucket.len());
        for idx in bucket {
            let task = source[idx];
            let activity = task_actor_activity(task, coordinator_session_id, activities);
            let state = classify_node_state(task, activity);
            let mut dep_indices = in_deps[idx].clone();
            sort_indices(&mut dep_indices, &source);
            let mut out_indices = out_deps[idx].clone();
            sort_indices(&mut out_indices, &source);

            let shown_dependents = out_indices.len() + usize::from(self_loop[idx]);
            let omitted_dependents = (task.dependents() as usize).saturating_sub(shown_dependents);

            ordered_keys.push(task.key.clone());
            nodes.push(GraphNode {
                task_id: task.id.clone(),
                task_key: task.key.clone(),
                stage: stage_index,
                state,
                frontier: state.is_frontier(),
                in_cycle: in_cycle[idx],
                blocked_by_keys: dep_indices
                    .into_iter()
                    .map(|i| source[i].key.clone())
                    .collect(),
                unblocks_keys: out_indices
                    .into_iter()
                    .map(|i| source[i].key.clone())
                    .collect(),
                omitted_dependencies: omitted_dependencies[idx],
                omitted_dependents,
            });
        }
        stages.push(GraphStage {
            index: stage_index,
            is_cycle_fallback: cycle_stage == Some(stage_index),
            nodes,
        });
    }

    let mut edges = Vec::new();
    for from_idx in 0..n {
        let from_stage = layer_of[from_idx].unwrap_or(0);
        let mut targets = out_deps[from_idx].clone();
        sort_indices(&mut targets, &source);
        for to_idx in targets {
            let to_stage = layer_of[to_idx].unwrap_or(0);
            edges.push(GraphEdge {
                from_key: source[from_idx].key.clone(),
                to_key: source[to_idx].key.clone(),
                from_stage,
                to_stage,
            });
        }
    }

    TaskGraph {
        stages,
        edges,
        ordered_keys,
        has_cycles,
        truncated,
    }
}

#[cfg(test)]
fn sort_indices(indices: &mut [usize], source: &[&Task]) {
    indices.sort_unstable_by(|&a, &b| {
        source[a]
            .order
            .cmp(&source[b].order)
            .then_with(|| source[a].key.cmp(&source[b].key))
    });
}
