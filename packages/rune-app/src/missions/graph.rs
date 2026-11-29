//! Pure topological task dependency graph (`mission-graph.tsx` / `mission-task-order.ts` parity)
//! and interactive stage-column rendering for the Missions right panel.
use super::task_rows::{
    OpenTask, TaskOpen, TaskRows, role_label, task_conversation_with_actors, title,
};
use crate::strings::{locale, t};
use codenomad_client::missions::{ActorState, Task, TaskStatus};
use rune::El;
use rune_theme_codenomad::{
    catalogue,
    git_panel::{self as theme},
    missions::{self as mtheme, ConnectorTone, Glyph, StatusTone},
};
use std::collections::{HashMap, HashSet};

/// Upper bound on tasks laid out in a single topological graph pass.
pub(super) const MAX_GRAPH_TASKS: usize = 512;

/// Display mode for a Mission's task list in the right panel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum TaskViewMode {
    List,
    Graph,
}

#[allow(clippy::derivable_impls)]
impl Default for TaskViewMode {
    fn default() -> Self {
        Self::List
    }
}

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
                &mtheme::CHECK_CIRCLE,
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
                &mtheme::PLAY,
                StatusTone::Running,
            ),
            Self::Ready => (
                t("missionsPanel.task.ready"),
                &mtheme::CIRCLE_DOT,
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
                StatusTone::Stopped,
            ),
        }
    }
}

/// Classify a single task node using task status, retirement replacement, and observed actor state.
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

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct GraphNode {
    pub task_id: String,
    pub task_key: String,
    pub title: String,
    pub role: String,
    pub layer: usize,
    pub order: u64,
    pub state: GraphNodeState,
    pub is_frontier: bool,
    pub retired: bool,
    pub in_cycle: bool,
    pub depends_on: Vec<String>,
    pub unblocks: Vec<String>,
    pub omitted_dependencies: usize,
    pub omitted_dependents: usize,
    pub actor_session: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct GraphEdge {
    pub from_key: String,
    pub to_key: String,
    pub from_layer: usize,
    pub to_layer: usize,
    pub satisfied: bool,
    pub in_cycle: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct GraphStage {
    pub index: usize,
    pub is_cycle_stage: bool,
    pub has_frontier: bool,
    pub nodes: Vec<GraphNode>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct TaskGraph {
    pub stages: Vec<GraphStage>,
    pub edges: Vec<GraphEdge>,
    pub ordered_keys: Vec<String>,
    pub frontier_keys: Vec<String>,
    pub has_cycles: bool,
    pub truncated: bool,
}

/// Pure, bounded topological layering of loaded Mission tasks mirroring `missionTaskOrder`.
///
/// - Deduplicates by `task.key`, preserving first appearance in `task.order`.
/// - Missing/unloaded `blocked_by` entries are counted in `omitted_dependencies` without failing.
/// - Self-loops and dependency cycles terminate deterministically in `O(V + E)` and are placed in
///   a final cycle fallback stage marked `is_cycle_stage = true`.
pub(super) fn build_graph(
    tasks: &TaskRows,
    coordinator: &str,
    actors: &HashSet<String>,
    activities: Option<&HashMap<String, ActorState>>,
) -> TaskGraph {
    let mut unique: Vec<&Task> = Vec::new();
    let mut index_by_key: HashMap<&str, usize> = HashMap::new();
    let mut truncated = false;
    for task in tasks.iter() {
        if index_by_key.contains_key(task.key.as_str()) {
            continue;
        }
        if unique.len() >= MAX_GRAPH_TASKS {
            truncated = true;
            break;
        }
        let idx = unique.len();
        index_by_key.insert(task.key.as_str(), idx);
        unique.push(task);
    }
    if unique.is_empty() {
        return TaskGraph::default();
    }

    let n = unique.len();
    let mut in_deps: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut out_deps: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut omitted_deps: Vec<usize> = vec![0; n];
    let mut self_loop: Vec<bool> = vec![false; n];
    let mut in_degree: Vec<usize> = vec![0; n];

    for (idx, task) in unique.iter().enumerate() {
        let mut seen_dep = HashSet::new();
        for dep_key in &task.blocked_by {
            if !seen_dep.insert(dep_key.as_str()) {
                continue;
            }
            if let Some(&dep_idx) = index_by_key.get(dep_key.as_str()) {
                if dep_idx == idx {
                    self_loop[idx] = true;
                    in_degree[idx] += 1;
                } else {
                    in_deps[idx].push(dep_idx);
                    out_deps[dep_idx].push(idx);
                    in_degree[idx] += 1;
                }
            } else {
                omitted_deps[idx] += 1;
            }
        }
    }

    // Kahn's algorithm by rounds: roots are round 0; each dependent lands at 1 + max(dep.round).
    let mut layer_of: Vec<Option<usize>> = vec![None; n];
    let mut ready: Vec<usize> = (0..n).filter(|&i| in_degree[i] == 0).collect();
    let mut next_layer = 0usize;
    while !ready.is_empty() && next_layer < n {
        let mut next = Vec::new();
        for &idx in &ready {
            layer_of[idx] = Some(next_layer);
        }
        for &idx in &ready {
            for &dependent in &out_deps[idx] {
                in_degree[dependent] = in_degree[dependent].saturating_sub(1);
                if in_degree[dependent] == 0 {
                    next.push(dependent);
                }
            }
        }
        ready = next;
        next_layer += 1;
    }

    // Any remaining tasks are part of or blocked by a cycle: place them deterministically in a
    // final fallback stage so rendering never loops or drops tasks.
    let mut has_cycles = false;
    let cycle_layer = next_layer;
    for idx in 0..n {
        if layer_of[idx].is_none() || self_loop[idx] {
            has_cycles = true;
            layer_of[idx] = Some(cycle_layer);
        }
    }

    let stage_count = if has_cycles {
        cycle_layer + 1
    } else {
        next_layer
    };
    let mut stage_buckets: Vec<Vec<usize>> = vec![Vec::new(); stage_count];
    for (idx, layer) in layer_of.iter().enumerate() {
        let slot = layer.unwrap_or(cycle_layer).min(stage_count - 1);
        stage_buckets[slot].push(idx);
    }
    for bucket in &mut stage_buckets {
        bucket.sort_by(|&a, &b| {
            unique[a]
                .order
                .cmp(&unique[b].order)
                .then_with(|| unique[a].key.cmp(&unique[b].key))
        });
    }

    let mut ordered_keys = Vec::with_capacity(n);
    let mut frontier_keys = Vec::new();
    let mut stages = Vec::with_capacity(stage_buckets.len());

    for (stage_idx, bucket) in stage_buckets.into_iter().enumerate() {
        if bucket.is_empty() {
            continue;
        }
        let is_cycle_stage = has_cycles && stage_idx == cycle_layer;
        let mut has_frontier = false;
        let mut nodes = Vec::with_capacity(bucket.len());
        for idx in bucket {
            let task = unique[idx];
            let actor_session = task_conversation_with_actors(coordinator, actors, task);
            let observed = task
                .actor_session_id()
                .filter(|id| *id != coordinator)
                .and_then(|id| activities.and_then(|map| map.get(id).copied()))
                .filter(|state| *state != ActorState::Unknown);
            let state = classify_node_state(task, observed);
            let retired = state == GraphNodeState::Retired;
            let in_cycle = is_cycle_stage || self_loop[idx];
            let is_frontier = !retired && !in_cycle && state == GraphNodeState::Ready;
            if is_frontier {
                has_frontier = true;
                frontier_keys.push(task.key.clone());
            }
            ordered_keys.push(task.key.clone());

            let depends_on = in_deps[idx]
                .iter()
                .map(|&dep| title(unique[dep]).to_owned())
                .collect();
            let unblocks = out_deps[idx]
                .iter()
                .map(|&dep| title(unique[dep]).to_owned())
                .collect();
            let total_dependents = task.dependents() as usize;
            let omitted_dependents = total_dependents.saturating_sub(out_deps[idx].len());

            nodes.push(GraphNode {
                task_id: task.id.clone(),
                task_key: task.key.clone(),
                title: title(task).to_owned(),
                role: task.role().to_owned(),
                layer: stage_idx,
                order: task.order,
                state,
                is_frontier,
                retired,
                in_cycle,
                depends_on,
                unblocks,
                omitted_dependencies: omitted_deps[idx],
                omitted_dependents,
                actor_session,
            });
        }
        stages.push(GraphStage {
            index: stage_idx,
            is_cycle_stage,
            has_frontier,
            nodes,
        });
    }

    let mut edges = Vec::new();
    for (to_idx, deps) in in_deps.iter().enumerate() {
        let to_layer = layer_of[to_idx].unwrap_or(cycle_layer);
        for &from_idx in deps {
            let from_layer = layer_of[from_idx].unwrap_or(cycle_layer);
            let in_cycle = has_cycles
                && (from_layer == cycle_layer || to_layer == cycle_layer || from_layer >= to_layer);
            edges.push(GraphEdge {
                from_key: unique[from_idx].key.clone(),
                to_key: unique[to_idx].key.clone(),
                from_layer,
                to_layer,
                satisfied: unique[from_idx].status == TaskStatus::Completed,
                in_cycle,
            });
        }
        if self_loop[to_idx] {
            edges.push(GraphEdge {
                from_key: unique[to_idx].key.clone(),
                to_key: unique[to_idx].key.clone(),
                from_layer: to_layer,
                to_layer,
                satisfied: false,
                in_cycle: true,
            });
        }
    }

    TaskGraph {
        stages,
        edges,
        ordered_keys,
        frontier_keys,
        has_cycles,
        truncated,
    }
}

/// Render the topological task graph into horizontally scrollable stage columns with directional
/// inter-stage connectors and clickable/keyboard-selectable task node cards.
pub(super) fn render_graph<S: 'static>(
    graph: &TaskGraph,
    open_task_id: Option<&str>,
    on_open: Option<TaskOpen<S>>,
    open_conversation: Option<OpenTask<S>>,
) -> El {
    let lang = locale();
    let steps_label = t("missions.playbook.steps");
    let total_stages = graph.stages.len();
    let mut columns = Vec::with_capacity(total_stages.saturating_mul(2));

    for (pos, stage) in graph.stages.iter().enumerate() {
        let stage_num = format!("{}", pos + 1);
        let region_label = format!("{steps_label} {}/{total_stages}", pos + 1);
        let count_label = stage.nodes.len().to_string();
        let mut node_els = Vec::with_capacity(stage.nodes.len());
        for node in &stage.nodes {
            let (status_label, glyph, tone) = node.state.meta();
            let role = role_label(&node.role);
            let role_opt = (!role.is_empty()).then_some(role.as_ref());
            let selected = on_open.is_some() && open_task_id == Some(node.task_id.as_str());
            let depends_on = (!node.depends_on.is_empty()).then(|| {
                let joined = node.depends_on.join(", ");
                catalogue::format(
                    lang,
                    "missions.control.task.blockedBy",
                    &[("tasks", &joined)],
                )
            });
            let unblocks = (!node.unblocks.is_empty()).then(|| {
                let joined = node.unblocks.join(", ");
                catalogue::format(lang, "missionsPanel.task.unblocks", &[("tasks", &joined)])
            });
            let omitted_note = format_omitted_note(lang, node);
            let mut desc_parts = vec![status_label.to_owned()];
            if let Some(deps) = &depends_on {
                desc_parts.push(deps.clone());
            }
            if let Some(out) = &unblocks {
                desc_parts.push(out.clone());
            }
            if let Some(omitted) = &omitted_note {
                desc_parts.push(omitted.clone());
            }
            let description = desc_parts.join(" · ");
            let help_text = format!("{} · {}", node.title, t("missions.control.task.details"));

            let conv_btn = node
                .actor_session
                .as_ref()
                .zip(open_conversation.as_ref())
                .map(|(session_id, open)| {
                    let sid = session_id.clone();
                    let open = open.clone();
                    theme::icon_button(
                        &mtheme::CONVERSATION,
                        t("missionsPanel.task.openConversation"),
                        false,
                        None,
                        move |s: &mut S, tx| {
                            open(s, sid.clone(), tx);
                            tx.instant();
                        },
                    )
                    .key(format!("mission-graph-open-{}", node.task_id))
                });

            let id = node.task_id.clone();
            let key = node.task_key.clone();
            let open_cb = on_open.clone();
            node_els.push(mtheme::graph_node_card(
                format!("mission-graph-node-{}", node.task_id),
                selected,
                node.is_frontier,
                node.retired,
                node.in_cycle,
                glyph,
                tone,
                &node.title,
                status_label,
                role_opt,
                depends_on.as_deref(),
                unblocks.as_deref(),
                omitted_note.as_deref(),
                &description,
                &help_text,
                conv_btn,
                move |s: &mut S, tx| {
                    if let Some(cb) = &open_cb {
                        cb(s, id.clone(), key.clone(), tx);
                    }
                },
            ));
        }

        columns.push(mtheme::graph_stage_column(
            format!("mission-graph-stage-{pos}"),
            &region_label,
            &stage_num,
            &count_label,
            stage.has_frontier,
            stage.is_cycle_stage,
            node_els,
        ));

        if let Some(next_stage) = graph.stages.get(pos + 1) {
            let crossing: Vec<&GraphEdge> = graph
                .edges
                .iter()
                .filter(|edge| edge.from_layer <= stage.index && edge.to_layer >= next_stage.index)
                .collect();
            let tone = if next_stage.is_cycle_stage || crossing.iter().any(|e| e.in_cycle) {
                ConnectorTone::Cycle
            } else if next_stage.has_frontier {
                ConnectorTone::Frontier
            } else if !crossing.is_empty() && crossing.iter().all(|e| e.satisfied) {
                ConnectorTone::Satisfied
            } else {
                ConnectorTone::Pending
            };
            columns.push(mtheme::graph_stage_connector(crossing.len(), tone));
        }
    }

    mtheme::graph_viewport(steps_label, columns)
}

fn format_omitted_note(lang: &str, node: &GraphNode) -> Option<String> {
    let mut parts = Vec::new();
    if node.omitted_dependencies > 0 {
        let count = node.omitted_dependencies.to_string();
        let key = if node.omitted_dependencies == 1 {
            "missionsPanel.task.omittedDependencies.one"
        } else {
            "missionsPanel.task.omittedDependencies.other"
        };
        parts.push(catalogue::format(lang, key, &[("count", &count)]));
    }
    if node.omitted_dependents > 0 {
        let count = node.omitted_dependents.to_string();
        let key = if node.omitted_dependents == 1 {
            "missionsPanel.task.omittedDependents.one"
        } else {
            "missionsPanel.task.omittedDependents.other"
        };
        parts.push(catalogue::format(lang, key, &[("count", &count)]));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}
