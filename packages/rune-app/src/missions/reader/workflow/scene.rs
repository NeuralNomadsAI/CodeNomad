//! Pure scene builder translating `Snapshot` + optional expanded sub-Missions into the neutral
//! `WorkflowScene` consumed by `rune_theme_codenomad::missions::workflow`.
use super::{
    super::{
        super::{
            detail::Snapshot,
            graph::{classify_row_state, is_retired, state_label, state_tone},
            task_rows::title as task_title,
            view::template_label,
        },
        current_task_report,
        task_meta::{format_role_model, verdict_tone},
    },
    WorkflowSelection, WorkflowViewMode,
    layout::{LayoutItem, arrange_dag},
};
use crate::strings::t;
use codenomad_client::missions::{Summary, Task, TaskStatus};
use rune_theme_codenomad::{
    catalogue,
    missions::{
        StatusTone,
        workflow::{
            WORKFLOW_METRICS, WorkflowEdge, WorkflowEdgeTone, WorkflowLoopRow, WorkflowNode,
            WorkflowNodeKind, WorkflowScene,
        },
    },
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    rc::Rc,
};

pub(super) const MAX_SUB_DEPTH: usize = 3;
const MAX_PER_ROW: usize = 4;
const BOARD_ORIGIN: [f32; 2] = [24.0, 24.0];

pub(super) struct SubSnapshotView<'a> {
    pub snapshot: Option<&'a Snapshot>,
    pub loading: bool,
    pub failed: bool,
}

/// Identifies which stage keys form true multi-round loops (`distinct rounds > 1 || max > 1`).
pub(super) fn loop_stages(tasks: &[Rc<Task>]) -> BTreeSet<String> {
    let mut by_stage: HashMap<&str, (BTreeSet<u32>, u32)> = HashMap::new();
    for task in tasks {
        if let Some(stage) = task.stage().filter(|s| !s.is_empty()) {
            let entry = by_stage.entry(stage).or_default();
            entry.0.insert(task.round());
            entry.1 = entry.1.max(task.round());
        }
    }
    by_stage
        .into_iter()
        .filter(|(_, (rounds, max_round))| rounds.len() > 1 || *max_round > 1)
        .map(|(stage, _)| stage.to_owned())
        .collect()
}

pub(super) fn step_node_id(prefix: &str, key: &str) -> String {
    format!("{prefix}step:{key}")
}

pub(super) fn loop_node_id(prefix: &str, stage: &str) -> String {
    format!("{prefix}loop:{stage}")
}

fn sub_prefix(child_id: &str) -> String {
    format!("sub:{child_id}:")
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_scene(
    snapshot: &Snapshot,
    summaries: &[Summary],
    sub_snapshots: &HashMap<String, SubSnapshotView<'_>>,
    expanded_subs: &HashSet<String>,
    mode: WorkflowViewMode,
    selection: Option<&WorkflowSelection>,
    asked: &HashSet<String>,
    root_status: (String, StatusTone),
    lang: &str,
) -> WorkflowScene {
    let root = &snapshot.header.root;
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut visited = HashSet::new();
    visited.insert(root.id.clone());

    let LevelOutput(mut top_items, mut top_nodes, mut top_edges, top_entry_ids) = build_level(
        snapshot,
        "",
        None,
        summaries,
        sub_snapshots,
        expanded_subs,
        mode,
        selection,
        asked,
        lang,
        0,
        &mut visited,
        &mut nodes,
        &mut edges,
    );

    let root_title = root
        .title
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            summaries
                .iter()
                .find(|row| row.id == root.id)
                .and_then(|row| row.title.as_deref())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or(&root.excerpt);
    let rev_label = catalogue::format(
        lang,
        "missions.workflow.revision",
        &[("revision", &root.revision.to_string())],
    );
    let root_node = WorkflowNode {
        id: "root".to_owned(),
        position: [0.0, 0.0],
        size: [WORKFLOW_METRICS.root_width, WORKFLOW_METRICS.root_height],
        parent: None,
        title: if root_title.is_empty() {
            root.id.clone()
        } else {
            root_title.to_owned()
        },
        help: (!root.excerpt.is_empty()).then(|| root.excerpt.clone()),
        kind: WorkflowNodeKind::Root {
            status_label: root_status.0,
            status_tone: root_status.1,
            playbook_label: Some(template_label(root.template()).to_owned()),
            revision_label: Some(rev_label),
        },
    };

    let offset = 1usize;
    let mut layout_items = Vec::with_capacity(top_items.len() + 1);
    layout_items.push(LayoutItem {
        dims: root_node.dims(),
        root: true,
    });
    layout_items.append(&mut top_items);
    let mut shifted_edges: Vec<(usize, usize)> = top_edges
        .drain(..)
        .map(|(from, to)| (from + offset, to + offset))
        .collect();
    for entry_idx in top_entry_ids {
        let to_id = top_nodes[entry_idx].id.clone();
        shifted_edges.push((0, entry_idx + offset));
        edges.push(WorkflowEdge {
            id: format!("edge:root->{to_id}"),
            from: "root".to_owned(),
            to: to_id,
            label: None,
            tone: WorkflowEdgeTone::Default,
            dashed: false,
        });
    }

    let (positions, _) = arrange_dag(
        &layout_items,
        &shifted_edges,
        &WORKFLOW_METRICS,
        BOARD_ORIGIN,
        MAX_PER_ROW,
    );
    let mut root_placed = root_node;
    root_placed.position = positions[0];
    let mut ordered_nodes = Vec::with_capacity(nodes.len() + top_nodes.len() + 1);
    ordered_nodes.push(root_placed);
    for (idx, mut node) in top_nodes.into_iter().enumerate() {
        node.position = positions[idx + offset];
        ordered_nodes.push(node);
    }
    ordered_nodes.append(&mut nodes);
    WorkflowScene {
        nodes: ordered_nodes,
        edges,
    }
}

struct LevelOutput(
    Vec<LayoutItem>,
    Vec<WorkflowNode>,
    Vec<(usize, usize)>,
    Vec<usize>,
);

#[allow(clippy::too_many_arguments)]
fn build_level(
    snapshot: &Snapshot,
    prefix: &str,
    parent_group: Option<&str>,
    summaries: &[Summary],
    sub_snapshots: &HashMap<String, SubSnapshotView<'_>>,
    expanded_subs: &HashSet<String>,
    mode: WorkflowViewMode,
    selection: Option<&WorkflowSelection>,
    asked: &HashSet<String>,
    lang: &str,
    depth: usize,
    visited: &mut HashSet<String>,
    nested_nodes: &mut Vec<WorkflowNode>,
    all_edges: &mut Vec<WorkflowEdge>,
) -> LevelOutput {
    let tasks = snapshot.tasks.shown();
    let mission_id = snapshot.header.root.id.as_str();
    let loops = loop_stages(tasks);

    let mut level_nodes: Vec<WorkflowNode> = Vec::new();
    let mut level_items: Vec<LayoutItem> = Vec::new();
    let mut key_to_node_idx: HashMap<&str, usize> = HashMap::new();
    let mut collapsed_groups: BTreeMap<String, Vec<&Task>> = BTreeMap::new();
    let mut node_retired: Vec<bool> = Vec::new();
    let mut node_active: Vec<bool> = Vec::new();

    for task_rc in tasks {
        let task = task_rc.as_ref();
        if mode == WorkflowViewMode::Collapsed
            && let Some(stage) = task.stage().filter(|s| loops.contains(*s))
        {
            collapsed_groups
                .entry(stage.to_owned())
                .or_default()
                .push(task);
            continue;
        }
        let node_id = step_node_id(prefix, &task.key);
        let state = classify_row_state(task, depth == 0 && asked.contains(&task.id));
        let retired = is_retired(task);
        let label = state_label(task, state).into_owned();
        let tone = state_tone(task, state);
        let active = !retired && matches!(task.status, TaskStatus::Dispatching | TaskStatus::Ready);

        let node = if task.is_sub_mission() {
            let child_id = task.child_mission_id();
            let expand = child_id.filter(|cid| {
                expanded_subs.contains(*cid) && depth < MAX_SUB_DEPTH && !visited.contains(*cid)
            });
            if let Some(cid) = expand {
                visited.insert(cid.to_owned());
                let sub_view = sub_snapshots.get(cid);
                let mut child_size = WORKFLOW_METRICS.group_min_size;
                let mut badge_label = label;
                let mut badge_tone = tone;
                if let Some(child_snap) = sub_view.and_then(|view| view.snapshot) {
                    let LevelOutput(c_items, c_nodes, c_edges, _) = build_level(
                        child_snap,
                        &sub_prefix(cid),
                        Some(&node_id),
                        summaries,
                        sub_snapshots,
                        expanded_subs,
                        mode,
                        selection,
                        asked,
                        lang,
                        depth + 1,
                        visited,
                        nested_nodes,
                        all_edges,
                    );
                    let [pt, pr, pb, pl] = WORKFLOW_METRICS.group_padding;
                    let (c_pos, c_extent) =
                        arrange_dag(&c_items, &c_edges, &WORKFLOW_METRICS, [pl, pt], MAX_PER_ROW);
                    for (idx, mut c_node) in c_nodes.into_iter().enumerate() {
                        c_node.position = c_pos[idx];
                        nested_nodes.push(c_node);
                    }
                    child_size = [
                        (c_extent[0] + pl + pr).max(WORKFLOW_METRICS.group_min_size[0]),
                        (c_extent[1] + pt + pb).max(WORKFLOW_METRICS.group_min_size[1]),
                    ];
                } else if sub_view.is_some_and(|view| view.failed) {
                    badge_label = t("missions.control.status.failed").to_owned();
                    badge_tone = StatusTone::Failed;
                } else {
                    badge_label = t("missions.control.loading").to_owned();
                }
                WorkflowNode {
                    id: node_id.clone(),
                    position: [0.0, 0.0],
                    size: child_size,
                    parent: parent_group.map(str::to_owned),
                    title: task_title(task).to_owned(),
                    help: task_help(task),
                    kind: WorkflowNodeKind::SubMissionGroup {
                        glyph: state.meta().glyph,
                        status_label: badge_label,
                        status_tone: badge_tone,
                        collapse_label: t("missions.workflow.subMission.collapse").to_owned(),
                        open_label: t("missions.workflow.subMission.open").to_owned(),
                    },
                }
            } else {
                let summary = sub_mission_summary(task, summaries);
                let can_expand = child_id.is_some_and(|cid| {
                    depth < MAX_SUB_DEPTH
                        && expanded_subs.len() < super::MAX_SUB_MISSIONS
                        && !visited.contains(cid)
                        && !expanded_subs.contains(cid)
                });
                WorkflowNode {
                    id: node_id.clone(),
                    position: [0.0, 0.0],
                    size: [
                        WORKFLOW_METRICS.sub_mission_width,
                        WORKFLOW_METRICS.sub_mission_height,
                    ],
                    parent: parent_group.map(str::to_owned),
                    title: task_title(task).to_owned(),
                    help: task_help(task),
                    kind: WorkflowNodeKind::SubMissionCard {
                        glyph: state.meta().glyph,
                        status_label: label,
                        status_tone: tone,
                        summary,
                        expand_label: if can_expand {
                            t("missions.workflow.subMission.expand").to_owned()
                        } else {
                            String::new()
                        },
                        open_label: t("missions.workflow.subMission.open").to_owned(),
                    },
                }
            }
        } else {
            let verdict = task
                .verdict()
                .or_else(|| current_task_report(task).and_then(|r| r.verdict()))
                .filter(|v| !v.is_empty());
            let mut role_model = format_role_model(task);
            if task.round() > 1 || task.stage().is_some_and(|s| loops.contains(s)) {
                let round_tag = format!("#{}", task.round());
                role_model = if role_model.is_empty() {
                    round_tag
                } else {
                    format!("{round_tag} · {role_model}")
                };
            }
            WorkflowNode {
                id: node_id.clone(),
                position: [0.0, 0.0],
                size: [WORKFLOW_METRICS.task_width, WORKFLOW_METRICS.task_height],
                parent: parent_group.map(str::to_owned),
                title: task_title(task).to_owned(),
                help: task_help(task),
                kind: WorkflowNodeKind::Task {
                    glyph: state.meta().glyph,
                    status_label: label,
                    status_tone: tone,
                    verdict_label: verdict.map(str::to_owned),
                    verdict_tone: verdict.map(|v| verdict_tone(v, tone)),
                    role_model,
                    retired,
                    changed_badge: None,
                },
            }
        };
        let idx = level_nodes.len();
        level_items.push(LayoutItem {
            dims: node.dims(),
            root: false,
        });
        level_nodes.push(node);
        node_retired.push(retired);
        node_active.push(active);
        key_to_node_idx.insert(&task.key, idx);
    }

    for (stage, mut members) in collapsed_groups {
        members.sort_by_key(|task| (task.round(), task.order));
        let rounds: BTreeSet<u32> = members.iter().map(|task| task.round()).collect();
        let rounds_key = if rounds.len() == 1 {
            "missions.workflow.loops.rounds.one"
        } else {
            "missions.workflow.loops.rounds.other"
        };
        let subtitle = catalogue::format(lang, rounds_key, &[("count", &rounds.len().to_string())]);
        let mut group_tone = StatusTone::Idle;
        let mut any_live = false;
        let mut any_active = false;
        let rows: Vec<WorkflowLoopRow> = members
            .iter()
            .map(|task| {
                let state = classify_row_state(task, depth == 0 && asked.contains(&task.id));
                let retired = is_retired(task);
                let tone = state_tone(task, state);
                if !retired {
                    any_live = true;
                    if tone_priority(tone) >= tone_priority(group_tone) {
                        group_tone = tone;
                    }
                    if matches!(task.status, TaskStatus::Dispatching | TaskStatus::Ready) {
                        any_active = true;
                    }
                }
                let verdict = task
                    .verdict()
                    .or_else(|| current_task_report(task).and_then(|r| r.verdict()))
                    .filter(|v| !v.is_empty());
                let selected = matches!(
                    selection,
                    Some(
                        WorkflowSelection::Task {
                            mission_id: sel_mid,
                            task_key: sel_key,
                        } | WorkflowSelection::SubMission {
                            mission_id: sel_mid,
                            step_key: sel_key,
                            ..
                        }
                    ) if sel_mid == mission_id && sel_key == &task.key
                );
                WorkflowLoopRow {
                    step_id: step_node_id(prefix, &task.key),
                    round_label: format!("#{}", task.round()),
                    title: task_title(task).to_owned(),
                    glyph: state.meta().glyph,
                    status_label: state_label(task, state).into_owned(),
                    status_tone: tone,
                    verdict_label: verdict.map(str::to_owned),
                    verdict_tone: verdict.map(|v| verdict_tone(v, tone)),
                    retired,
                    selected,
                }
            })
            .collect();
        let node = WorkflowNode {
            id: loop_node_id(prefix, &stage),
            position: [0.0, 0.0],
            size: [
                WORKFLOW_METRICS.loop_width,
                WORKFLOW_METRICS.collapsed_loop_height(rows.len()),
            ],
            parent: parent_group.map(str::to_owned),
            title: stage.clone(),
            help: None,
            kind: WorkflowNodeKind::CollapsedLoop {
                subtitle,
                status_tone: group_tone,
                rows,
            },
        };
        let idx = level_nodes.len();
        level_items.push(LayoutItem {
            dims: node.dims(),
            root: false,
        });
        level_nodes.push(node);
        node_retired.push(!any_live);
        node_active.push(any_active);
        for task in members {
            key_to_node_idx.insert(&task.key, idx);
        }
    }

    let mut level_edges = Vec::new();
    let mut seen_edges = HashSet::new();
    let mut has_incoming = vec![false; level_nodes.len()];
    for task_rc in tasks {
        let task = task_rc.as_ref();
        let Some(&to_idx) = key_to_node_idx.get(task.key.as_str()) else {
            continue;
        };
        for dep_key in &task.blocked_by {
            let Some(&from_idx) = key_to_node_idx.get(dep_key.as_str()) else {
                continue;
            };
            if from_idx == to_idx || !seen_edges.insert((from_idx, to_idx)) {
                continue;
            }
            has_incoming[to_idx] = true;
            level_edges.push((from_idx, to_idx));
            let muted = node_retired[from_idx] || node_retired[to_idx];
            let tone = if muted {
                WorkflowEdgeTone::Muted
            } else if node_active[to_idx] {
                WorkflowEdgeTone::Active
            } else {
                WorkflowEdgeTone::Default
            };
            let from_id = &level_nodes[from_idx].id;
            let to_id = &level_nodes[to_idx].id;
            all_edges.push(WorkflowEdge {
                id: format!("edge:{from_id}->{to_id}"),
                from: from_id.clone(),
                to: to_id.clone(),
                label: None,
                tone,
                dashed: muted,
            });
        }
    }

    if mode == WorkflowViewMode::Expanded {
        for stage in &loops {
            let mut rounds: BTreeMap<u32, Vec<(u64, usize)>> = BTreeMap::new();
            for task_rc in tasks {
                let task = task_rc.as_ref();
                if task.stage() == Some(stage.as_str())
                    && let Some(&idx) = key_to_node_idx.get(task.key.as_str())
                {
                    rounds
                        .entry(task.round())
                        .or_default()
                        .push((task.order, idx));
                }
            }
            let round_lists: Vec<Vec<usize>> = rounds
                .into_values()
                .map(|mut list| {
                    list.sort_by_key(|&(order, _)| order);
                    list.into_iter().map(|(_, idx)| idx).collect()
                })
                .collect();
            for pair in round_lists.windows(2) {
                let Some(&from_idx) = pair[0].last() else {
                    continue;
                };
                let Some(&to_idx) = pair[1].first() else {
                    continue;
                };
                if from_idx == to_idx || !seen_edges.insert((from_idx, to_idx)) {
                    continue;
                }
                has_incoming[to_idx] = true;
                level_edges.push((from_idx, to_idx));
                let from_id = &level_nodes[from_idx].id;
                let to_id = &level_nodes[to_idx].id;
                all_edges.push(WorkflowEdge {
                    id: format!("edge:{from_id}->{to_id}"),
                    from: from_id.clone(),
                    to: to_id.clone(),
                    label: None,
                    tone: WorkflowEdgeTone::Muted,
                    dashed: true,
                });
            }
        }
    }

    let entries: Vec<usize> = (0..level_nodes.len())
        .filter(|&i| !has_incoming[i])
        .collect();
    LevelOutput(level_items, level_nodes, level_edges, entries)
}

fn tone_priority(tone: StatusTone) -> u8 {
    match tone {
        StatusTone::Failed => 8,
        StatusTone::Blocked => 7,
        StatusTone::Running => 6,
        StatusTone::Paused => 5,
        StatusTone::Prepared => 4,
        StatusTone::Completed => 3,
        StatusTone::Stopped => 2,
        StatusTone::Neutral => 1,
        StatusTone::Idle => 0,
    }
}

fn task_help(task: &Task) -> Option<String> {
    let name = task_title(task);
    match current_task_report(task).and_then(|report| report.excerpt()) {
        Some(excerpt) if !excerpt.is_empty() => Some(format!("{name}\n\n{excerpt}")),
        _ => (!name.is_empty()).then(|| name.to_owned()),
    }
}

fn sub_mission_summary(task: &Task, summaries: &[Summary]) -> String {
    if let Some(child_id) = task.child_mission_id()
        && let Some(row) = summaries.iter().find(|row| row.id == child_id)
    {
        if let Some(count) = row.task_count {
            return format!("{count} {}", t("missionsPanel.tasks"));
        }
        if !row.objective.is_empty() {
            return row.objective.clone();
        }
    }
    t("missions.node.subMission").to_owned()
}
