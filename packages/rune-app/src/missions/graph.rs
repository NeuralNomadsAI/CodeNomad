//! Cached per-row left dependency rail (`mission-graph.tsx` / `mission-graph.css` parity)
//! and task row state classification (`mission-task-tree.tsx` / `mission-task-tree.css`).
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

/// Upper bound on parallel left-rail lanes so narrow viewports keep task title room.
/// Edges beyond this cap render as dashed stubs at both endpoints instead of sharing a lane.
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

/// Visual metadata for a classified task state:
/// - `mark_tone` mirrors `mission-task-tree.css:23-33` (`--accent-primary` for assigned/ready/waiting,
///   `--session-status-working-fg` for active, `--session-status-permission-fg` for input,
///   `--text-muted` for done/blocked/failed/retired).
/// - `badge_tone` drives semantic status pills in both task rows and the Mission Reader header.
#[derive(Clone, Copy, Debug)]
pub(super) struct TaskStateMeta {
    pub label: &'static str,
    pub glyph: &'static Glyph,
    pub mark_tone: StatusTone,
    pub badge_tone: StatusTone,
}

impl GraphNodeState {
    pub(super) fn meta(self) -> TaskStateMeta {
        match self {
            Self::Done => TaskStateMeta {
                label: t("missionsPanel.task.done"),
                glyph: &mtheme::CHECK,
                mark_tone: StatusTone::Idle,
                badge_tone: StatusTone::Completed,
            },
            Self::Active => TaskStateMeta {
                label: t("missionsPanel.task.active"),
                glyph: &mtheme::CIRCLE_DOT,
                mark_tone: StatusTone::Running,
                badge_tone: StatusTone::Running,
            },
            Self::Input => TaskStateMeta {
                label: t("missionsPanel.task.input"),
                glyph: &mtheme::MESSAGE_CIRCLE_QUESTION,
                mark_tone: StatusTone::Blocked,
                badge_tone: StatusTone::Blocked,
            },
            Self::Assigned => TaskStateMeta {
                label: t("missionsPanel.task.assigned"),
                glyph: &mtheme::CIRCLE,
                mark_tone: StatusTone::Prepared,
                badge_tone: StatusTone::Prepared,
            },
            Self::Ready => TaskStateMeta {
                label: t("missionsPanel.task.ready"),
                glyph: &mtheme::CIRCLE,
                mark_tone: StatusTone::Prepared,
                badge_tone: StatusTone::Prepared,
            },
            Self::Waiting => TaskStateMeta {
                label: t("missionsPanel.task.waiting"),
                glyph: &mtheme::CLOCK,
                mark_tone: StatusTone::Prepared,
                badge_tone: StatusTone::Neutral,
            },
            Self::Blocked => TaskStateMeta {
                label: t("missionsPanel.task.blocked"),
                glyph: &mtheme::ALERT_TRIANGLE,
                mark_tone: StatusTone::Idle,
                badge_tone: StatusTone::Blocked,
            },
            Self::Failed => TaskStateMeta {
                label: t("missionsPanel.task.failed"),
                glyph: &mtheme::X_CIRCLE,
                mark_tone: StatusTone::Idle,
                badge_tone: StatusTone::Failed,
            },
            Self::Retired => TaskStateMeta {
                label: t("missionsPanel.task.retired"),
                glyph: &mtheme::CIRCLE_SLASH,
                mark_tone: StatusTone::Idle,
                badge_tone: StatusTone::Idle,
            },
        }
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

/// Mirror `missionTaskRowState` in `packages/ui/src/components/mission-task-tree.tsx`:
/// an open question (`asked`) takes precedence, followed by the declared non-coordinator actor's
/// observed activity, falling back to the task's owned conversation activity.
pub(super) fn classify_row_state(
    task: &Task,
    coordinator_session_id: &str,
    activities: Option<&HashMap<String, ActorState>>,
    conversation: Option<&str>,
    asked: bool,
) -> GraphNodeState {
    if asked {
        return GraphNodeState::Input;
    }
    let actor = task
        .actor_session_id()
        .filter(|id| *id != coordinator_session_id);
    let observed = actor
        .and_then(|id| activities?.get(id).copied())
        .filter(|state| *state != ActorState::Unknown);
    let activity = observed.or_else(|| {
        let fallback = conversation.filter(|id| *id != coordinator_session_id)?;
        activities?
            .get(fallback)
            .copied()
            .filter(|state| *state != ActorState::Unknown)
    });
    classify_node_state(task, activity)
}

/// Cached per-row left dependency rail matching `packages/ui/src/components/mission-graph.tsx`.
#[derive(Clone, Debug, Default)]
pub(super) struct RailLayout {
    pub linked: bool,
    #[cfg(test)]
    pub lane_count: usize,
    #[cfg(test)]
    pub width: f32,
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

/// Iterative Tarjan SCC in O(V + E): marks only genuine cycle members (SCC size > 1) and
/// self-loops, never innocent downstream acyclic tasks.
#[cfg(test)]
pub(super) fn cycle_members(out_deps: &[Vec<usize>], self_loop: &[bool]) -> Vec<bool> {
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

/// Build the cached `mission-graph.tsx` left dependency rail layout in O(n * lanes) for all
/// loaded rows. Spans never overlap on the same lane; edges exceeding `MAX_RAIL_LANES` degrade
/// to dashed omitted stubs at both endpoints rather than connecting unrelated intermediate rows.
pub(super) fn build_rail_layout(rows: &[Rc<Task>], keys: &HashMap<String, usize>) -> RailLayout {
    let n = rows.len();
    if n == 0 {
        return RailLayout::default();
    }

    let mut out_deps: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut self_loop = vec![false; n];
    let mut omitted_deps = vec![0usize; n];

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
                }
                None => {
                    omitted_deps[to_idx] += 1;
                }
            }
        }
    }

    let mut omitted = Vec::with_capacity(n);
    for i in 0..n {
        let shown_dependents = out_deps[i].len() + usize::from(self_loop[i]);
        let missing_dependents = (rows[i].dependents() as usize).saturating_sub(shown_dependents);
        omitted.push((omitted_deps[i], missing_dependents));
    }

    // Exact parity with `mission-task-tree.tsx:115`: any blockedBy or dependents shows the rail.
    let linked = rows
        .iter()
        .any(|task| !task.blocked_by.is_empty() || task.dependents() > 0);
    if !linked {
        return RailLayout {
            linked: false,
            omitted,
            ..RailLayout::default()
        };
    }

    // Greedy lane packing mirroring `mission-graph.tsx:80-96`:
    // A lane ending at or before `span_start` is immediately reusable so chains stay straight.
    // When all `MAX_RAIL_LANES` are occupied, never merge unrelated edges onto an active lane:
    // emit dashed stubs at both ends instead.
    let mut lane_ends: Vec<usize> = Vec::new();
    let mut source_lane: Vec<Option<usize>> = vec![None; n];
    let mut spans: Vec<(usize, usize, usize)> = Vec::new();
    let mut overflow_up = vec![false; n];
    let mut overflow_down = vec![false; n];

    for from_idx in 0..n {
        if out_deps[from_idx].is_empty() && !self_loop[from_idx] {
            continue;
        }
        let min_target = out_deps[from_idx].iter().copied().min().unwrap_or(from_idx);
        let max_target = out_deps[from_idx].iter().copied().max().unwrap_or(from_idx);
        let span_start = from_idx.min(min_target);
        let span_end = from_idx.max(max_target);
        let lane = if let Some(free) = lane_ends.iter().position(|&end| end <= span_start) {
            lane_ends[free] = span_end;
            Some(free)
        } else if lane_ends.len() < MAX_RAIL_LANES {
            let next = lane_ends.len();
            lane_ends.push(span_end);
            Some(next)
        } else {
            None
        };
        if let Some(lane) = lane {
            source_lane[from_idx] = Some(lane);
            if span_start < span_end {
                spans.push((span_start, span_end, lane));
            }
        } else {
            if self_loop[from_idx] {
                overflow_up[from_idx] = true;
                overflow_down[from_idx] = true;
            }
            for &to_idx in &out_deps[from_idx] {
                if to_idx > from_idx {
                    overflow_down[from_idx] = true;
                    overflow_up[to_idx] = true;
                } else {
                    overflow_up[from_idx] = true;
                    overflow_down[to_idx] = true;
                }
            }
        }
    }

    let lane_count = lane_ends.len();
    let width = if lane_count == 0 {
        MISSION_GRAPH_WIDTH
    } else {
        (FIRST_LANE + (lane_count.saturating_sub(1) as f32) * LANE_STEP + LANE_MARGIN)
            .max(MISSION_GRAPH_WIDTH)
    };

    // Per-row lane state and horizontal arm assembly.
    let mut row_lanes: Vec<Vec<Option<RailVertical>>> = vec![vec![None; lane_count]; n];
    let mut row_arm: Vec<Option<f32>> = vec![None; n];

    for (span_start, span_end, lane) in spans {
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
                None => kind,
                Some(prev_kind) => merge_vertical(prev_kind, kind),
            });
        }
    }

    for from_idx in 0..n {
        let Some(lane) = source_lane[from_idx] else {
            continue;
        };
        let lx = lane_x(lane);
        record_arm(&mut row_arm[from_idx], lx);
        for &to_idx in &out_deps[from_idx] {
            record_arm(&mut row_arm[to_idx], lx);
        }
    }

    let mut per_row = Vec::with_capacity(n);
    for i in 0..n {
        let lanes = row_lanes[i]
            .iter()
            .enumerate()
            .filter_map(|(lane, slot)| {
                let span = (*slot)?;
                Some(RailLane {
                    x: lane_x(lane),
                    span,
                })
            })
            .collect();
        let (omitted_up, omitted_down) = omitted[i];
        per_row.push(RowRail {
            width,
            lanes,
            horizontal_from: row_arm[i],
            omitted_up: omitted_up > 0 || overflow_up[i],
            omitted_down: omitted_down > 0 || overflow_down[i],
        });
    }

    RailLayout {
        linked: true,
        #[cfg(test)]
        lane_count,
        #[cfg(test)]
        width,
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

fn record_arm(slot: &mut Option<f32>, x: f32) {
    match slot {
        None => *slot = Some(x),
        Some(prev_x) => {
            if x < *prev_x {
                *prev_x = x;
            }
        }
    }
}
