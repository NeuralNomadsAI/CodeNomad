//! Node view of a Mission: every loaded task is one node, every dependency one curve. It shows
//! what agents recorded and changes nothing.
use super::{
    super::{
        detail::Snapshot,
        directory::Panel,
        graph::{GraphNodeState, classify_row_state},
        task_rows::{role_label, title},
    },
    ReaderTarget, current_task_report,
    view::Scoped,
};
use crate::strings::{locale, t};
use codenomad_client::missions::Task;
use rune::{El, col};
use rune_theme_codenomad::{
    catalogue, feedback,
    missions::{self as mtheme, ActionTone, NodePlace},
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    rc::Rc,
};

const PER_ROW: usize = 4;

fn node_key(task_id: &str) -> String {
    format!("mission-node-{task_id}")
}

/// The Summary / Node view choice, or on a task page a compact way back to the nodes.
pub(super) fn mode_switch<S: 'static>(
    panel: &Panel,
    target: &ReaderTarget,
    scoped: &Scoped<S>,
) -> Option<El> {
    let owner = scoped.clone();
    match target {
        ReaderTarget::Overview { .. } => Some(mtheme::reader_mode_switch(
            t("missions.control.overview"),
            [t("missionsPanel.overview"), t("missionsPanel.nodeView")],
            usize::from(panel.reader.is_graph_open()),
            locale(),
            move |s: &mut S, index, tx| {
                if let Some(panel) = owner.get(s) {
                    panel.reader.show_graph(index == 1);
                    panel.wake();
                    tx.instant();
                }
            },
        )),
        ReaderTarget::Task {
            mission_id,
            task_id,
            ..
        } => {
            let mission_id = mission_id.clone();
            let has_card = panel.detail.snapshot.as_ref().is_some_and(|snapshot| {
                let mut tasks = snapshot.tasks.displayed().iter();
                tasks.any(|task| task.id == *task_id)
            });
            let node = if has_card {
                node_key(task_id)
            } else {
                "mission-reader-mode-1".to_owned()
            };
            Some(
                mtheme::toolbar_icon_button(
                    &mtheme::WORKFLOW,
                    t("missionsPanel.nodeView"),
                    ActionTone::Neutral,
                    false,
                    false,
                    None,
                    move |s: &mut S, tx| {
                        if let Some(panel) = owner.get(s) {
                            panel.reader.show_graph(true);
                            panel.select_mission(&mission_id);
                            panel.wake();
                            tx.scroll_into_view(node.clone());
                            tx.focus_when_shown(node.clone(), tx.focus_visible());
                            tx.instant();
                        }
                    },
                )
                .key("mission-reader-nodes"),
            )
        }
        ReaderTarget::Playbook { .. } => None,
    }
}

pub(super) fn graph_body<S: 'static>(
    panel: &Panel,
    snapshot: &Snapshot,
    mission_id: &str,
    scoped: &Scoped<S>,
) -> El {
    let tasks = snapshot.tasks.displayed();
    if tasks.is_empty() && panel.detail.failed && !panel.detail.busy() {
        return rune::el();
    }
    if tasks.is_empty() {
        let key = if snapshot.header.tasks.page.total > 0 {
            "missions.control.loading"
        } else {
            "missionsPanel.nodeView.empty"
        };
        return mtheme::reader_column(col().child(feedback::status_note(t(key))));
    }
    let Arranged {
        places,
        links,
        extent,
    } = arrange(tasks);
    let names: HashMap<&str, &str> = tasks
        .iter()
        .map(|task| (task.key.as_str(), title(task)))
        .collect();
    let coordinator = snapshot.header.root.coordinator_session_id();
    let actors = panel.observation.actor_states();
    let questions = panel.questions().by_task;
    let nodes = tasks
        .iter()
        .zip(places)
        .map(|(task, place)| {
            let current = snapshot.tasks.contains(&task.key);
            let state = classify_row_state(
                task,
                coordinator,
                current.then_some(actors.as_ref()),
                questions.contains_key(&task.id),
            );
            let meta = state.meta();
            let kind = if task.is_sub_mission() {
                t("missions.node.subMission").into()
            } else {
                role_label(task.role())
            };
            let detail = if kind.is_empty() {
                meta.label.to_owned()
            } else {
                format!("{} · {kind}", meta.label)
            };
            let mut description = detail.clone();
            if !task.blocked_by.is_empty() {
                let needs: Vec<&str> = task
                    .blocked_by
                    .iter()
                    .map(|key| names.get(key.as_str()).copied().unwrap_or(key))
                    .collect();
                let needs = catalogue::format(
                    locale(),
                    "missions.control.task.blockedBy",
                    &[("tasks", &needs.join(", "))],
                );
                description = format!("{description} · {needs}");
            }
            let name = title(task);
            let help = match current_task_report(snapshot, task).and_then(|report| report.excerpt())
            {
                Some(excerpt) if !excerpt.is_empty() => format!("{name}\n\n{excerpt}"),
                _ => name.to_owned(),
            };
            let owner = scoped.clone();
            let (mission, id, key) = (mission_id.to_owned(), task.id.clone(), task.key.clone());
            let node = mtheme::task_node(
                node_key(&task.id),
                meta.glyph,
                meta.mark_tone,
                state == GraphNodeState::Retired,
                name,
                &detail,
                &description,
                &help,
                move |s: &mut S, tx| {
                    if let Some(panel) = owner.get(s) {
                        panel.select_task(&mission, &id, &key);
                        panel.wake();
                        tx.focus("mission-reader-close", tx.focus_visible());
                        tx.instant();
                    }
                },
            );
            (place, if current { node } else { node.inert() })
        })
        .collect();
    mtheme::node_view(
        t("missionsPanel.tasks"),
        nodes,
        &links,
        extent,
        catalogue::direction(locale()) == "rtl",
    )
}

struct Arranged {
    places: Vec<NodePlace>,
    links: Vec<(usize, usize)>,
    /// Columns and rows used.
    extent: [usize; 2],
}

/// Puts each task below everything it depends on, at most [`PER_ROW`] per row, and tasks without
/// any link last. Dependencies on tasks that are not loaded are left out.
fn arrange(tasks: &[Rc<Task>]) -> Arranged {
    let count = tasks.len();
    let index: HashMap<&str, usize> = tasks
        .iter()
        .enumerate()
        .map(|(i, task)| (task.key.as_str(), i))
        .collect();
    let mut links = Vec::new();
    let mut before = vec![Vec::new(); count];
    let mut after = vec![Vec::new(); count];
    for (to, task) in tasks.iter().enumerate() {
        let mut seen = HashSet::from([to]);
        for from in task
            .blocked_by
            .iter()
            .filter_map(|key| index.get(key.as_str()).copied())
        {
            if seen.insert(from) {
                links.push((from, to));
                before[to].push(from);
                after[from].push(to);
            }
        }
    }

    // A cycle never reaches the queue: its tasks keep the depth known so far.
    let mut depth = vec![0; count];
    let mut waiting: Vec<usize> = before.iter().map(Vec::len).collect();
    let mut ready: VecDeque<usize> = (0..count).filter(|&i| waiting[i] == 0).collect();
    while let Some(from) = ready.pop_front() {
        for &to in &after[from] {
            depth[to] = depth[to].max(depth[from] + 1);
            waiting[to] -= 1;
            if waiting[to] == 0 {
                ready.push_back(to);
            }
        }
    }
    let unlinked = depth.iter().max().map_or(0, |deepest| deepest + 1);
    let mut layers = vec![Vec::new(); unlinked + 1];
    for i in 0..count {
        let alone = before[i].is_empty() && after[i].is_empty();
        layers[if alone { unlinked } else { depth[i] }].push(i);
    }

    let columns = layers
        .iter()
        .map(|layer| layer.len().min(PER_ROW))
        .max()
        .unwrap_or(0);
    let mut places = vec![[0.0, 0.0]; count];
    let mut row = 0;
    for mut layer in layers {
        // Under the average of its dependencies, a node keeps its curves short.
        layer.sort_by_cached_key(|&i| {
            let sum: f32 = before[i].iter().map(|&from| places[from][0]).sum();
            (sum / before[i].len().max(1) as f32 * 1000.0) as i64
        });
        for line in layer.chunks(PER_ROW) {
            let start = (columns - line.len()) as f32 / 2.0;
            for (column, &i) in line.iter().enumerate() {
                places[i] = [start + column as f32, row as f32];
            }
            row += 1;
        }
    }
    Arranged {
        places,
        links,
        extent: [columns, row],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tasks(plan: &[(&str, &[&str])]) -> Vec<Rc<Task>> {
        plan.iter()
            .enumerate()
            .map(|(order, (key, needs))| {
                Rc::new(
                    serde_json::from_value(json!({
                        "id": key, "key": key, "title": key, "role": "specialist",
                        "status": "ready", "blockedBy": needs, "order": order,
                        "createdAt": 1, "updatedAt": 1, "dependents": 0,
                        "reportCount": 0, "outstandingExecution": false,
                    }))
                    .unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn a_task_sits_below_all_it_depends_on_and_unlinked_tasks_come_last() {
        let plan = tasks(&[
            ("alone", &[]),
            ("review", &["fix", "find"]),
            ("find", &[]),
            ("fix", &["find", "find", "not-loaded"]),
        ]);
        let graph = arrange(&plan);
        let rows: Vec<f32> = graph.places.iter().map(|place| place[1]).collect();
        assert_eq!(rows, [3.0, 2.0, 0.0, 1.0]);
        assert_eq!(graph.links, [(3, 1), (2, 1), (2, 3)]);
        assert_eq!(graph.extent, [1, 4]);
    }

    #[test]
    fn wide_plans_wrap_and_no_two_tasks_share_a_place() {
        let keys: Vec<String> = (0..11).map(|i| format!("t{i}")).collect();
        let plan: Vec<(&str, &[&str])> = keys.iter().map(|key| (key.as_str(), &[][..])).collect();
        let graph = arrange(&tasks(&plan));
        assert_eq!(graph.extent, [PER_ROW, 3]);
        let taken: HashSet<_> = graph
            .places
            .iter()
            .map(|[column, row]| (column.to_bits(), row.to_bits()))
            .collect();
        assert_eq!(taken.len(), 11);
    }

    #[test]
    fn a_cycle_or_a_self_dependency_still_shows_every_task() {
        let graph = arrange(&tasks(&[
            ("a", &["b"]),
            ("b", &["a"]),
            ("c", &["c"]),
            ("d", &["a"]),
        ]));
        assert_eq!(graph.places.len(), 4);
        assert_eq!(graph.links, [(1, 0), (0, 1), (0, 3)]);
    }
}
