use super::{
    super::{
        detail::Snapshot,
        directory::{Panel, SelectedTask},
    },
    BodyStatus, overview_progress,
    sections::{body_status_note, local_section, remote_section},
    view::Scoped,
};
use crate::strings::t;
use codenomad_client::{
    missions::{ContentSelector, Report, Task, TaskStatus},
    session_goal::{Action as GoalAction, GoalStatus},
};
use rune::{El, Tx};
use rune_theme_codenomad::{
    layout, missions as mtheme,
    status_panel::{self, AutomationBadgeTone, GoalLine},
};
use std::collections::HashSet;

pub(super) fn overview_body<S: 'static>(
    mut body: El,
    panel: &Panel,
    snapshot: &Snapshot,
    project_id: &str,
    mission_id: &str,
    scoped: &Scoped<S>,
) -> El {
    let root = &snapshot.header.root;
    if let Some((phase, turns, tokens)) = root.autonomy() {
        let label = t(match phase {
            "children" => "missions.autonomy.children",
            "quota" => "missions.autonomy.quota",
            "stalled" => "missions.autonomy.stalled",
            "budget" => "missions.autonomy.budget",
            "blocked" => "missions.control.report.outcome.blocked",
            "waiting_input" => "missionsPanel.task.input",
            "interrupted" => "missions.control.run.paused",
            "error" => "missions.control.status.failed",
            _ => "missionsPanel.state.inProgress",
        });
        let line = t("missions.autonomy.line")
            .replace("{state}", label)
            .replace("{turns}", &turns.to_string())
            .replace("{tokens}", &tokens.to_string());
        body = body.child(rune_theme_codenomad::feedback::status_note(line));
    } else if let Some(goal_el) = coordinator_goal_line(panel, scoped) {
        body = body.child(goal_el);
    }
    let has_summary = root.body("summary").is_some_and(|b| b.characters > 0);

    if has_summary {
        body = body.child(remote_section(
            panel,
            scoped,
            "summary",
            "missions.control.summary",
            project_id,
            mission_id,
            ContentSelector::mission("summary"),
            false,
        ));
    } else {
        let (recorded, blockers) = overview_progress(snapshot);
        if !recorded.is_empty() {
            body = body.child(progress_section(
                panel,
                snapshot,
                project_id,
                mission_id,
                scoped,
                "recorded",
                "missions.tracking.recorded",
                &recorded,
            ));
        }
        if !blockers.is_empty() {
            body = body.child(progress_section(
                panel,
                snapshot,
                project_id,
                mission_id,
                scoped,
                "obstacles",
                "missions.tracking.obstacles",
                &blockers,
            ));
        }
    }

    if root.body("objective").is_some() {
        body = body.child(remote_section(
            panel,
            scoped,
            "objective",
            "missions.control.objective",
            project_id,
            mission_id,
            ContentSelector::mission("objective"),
            false,
        ));
    } else if !root.excerpt.is_empty() {
        body = body.child(local_section(
            panel,
            scoped,
            "objective",
            "missions.control.objective",
            &root.excerpt,
            false,
            true,
        ));
    }

    if root.body("notes").is_some_and(|b| b.characters > 0) {
        body = body.child(remote_section(
            panel,
            scoped,
            "notes",
            "missions.control.notes",
            project_id,
            mission_id,
            ContentSelector::mission("notes"),
            false,
        ));
    }
    body
}

fn coordinator_goal_line<S: 'static>(panel: &Panel, scoped: &Scoped<S>) -> Option<El> {
    let goal = panel.reader.coordinator_goal.goal()?;
    let (status, tone) = match goal.status {
        GoalStatus::Active => (
            "instanceShell.goal.status.active",
            AutomationBadgeTone::Active,
        ),
        GoalStatus::Paused => (
            "instanceShell.goal.status.paused",
            AutomationBadgeTone::Paused,
        ),
        GoalStatus::Complete => (
            "instanceShell.goal.status.complete",
            AutomationBadgeTone::Done,
        ),
    };
    let rounds = goal.rounds.to_string();
    let max = goal.max_rounds.to_string();
    let rounds_label = t("instanceShell.goal.rounds")
        .replace("{rounds}", &rounds)
        .replace("{max}", &max);
    let action_handler = |action: GoalAction| {
        let owner = scoped.clone();
        let goal_id = goal.id.clone();
        move |s: &mut S, _: &mut Tx| {
            if let Some(p) = owner.get(s) {
                p.reader
                    .coordinator_goal
                    .run(&p.backend, &p.wake, &goal_id, action);
            }
        }
    };
    let toggle = match goal.status {
        GoalStatus::Active => Some((
            &status_panel::PAUSE,
            t("instanceShell.goal.actions.pause"),
            action_handler(GoalAction::Pause),
        )),
        GoalStatus::Paused => Some((
            &status_panel::PLAY,
            t("instanceShell.goal.actions.resume"),
            action_handler(GoalAction::Resume),
        )),
        GoalStatus::Complete => None,
    };
    Some(status_panel::goal_line_with_prefix(
        "mission-reader-goal",
        GoalLine {
            label: t("instanceShell.goal.label"),
            status: t(status),
            tone,
            objective: &goal.objective,
            reason: goal.reason.as_deref().unwrap_or_default(),
            rounds: &format!("{rounds}/{max}"),
            rounds_label: &rounds_label,
            disabled: panel.reader.coordinator_goal.disabled(),
            busy: panel.reader.coordinator_goal.busy(),
        },
        toggle,
        t("instanceShell.goal.actions.clear"),
        action_handler(GoalAction::Clear),
    ))
}

#[allow(clippy::too_many_arguments)]
fn progress_section<S: 'static>(
    panel: &Panel,
    snapshot: &Snapshot,
    project_id: &str,
    mission_id: &str,
    scoped: &Scoped<S>,
    name: &str,
    label_key: &str,
    entries: &[(&Task, &Report)],
) -> El {
    let mut parts = Vec::new();
    let mut task_keys = Vec::new();
    let mut all_complete = true;
    let mut errors = Vec::new();
    for (task, report) in entries {
        let title = if task.title.is_empty() {
            task.key.as_str()
        } else {
            task.title.as_str()
        };
        let selector = ContentSelector::report(report.id.clone(), "summary");
        let view = panel.reader.body_view(project_id, mission_id, &selector);
        if report.body("summary").is_some_and(|b| b.characters > 0) && view.text.is_none() {
            all_complete = false;
        }
        if view.status == BodyStatus::Error {
            errors.push((
                (project_id.to_owned(), mission_id.to_owned(), selector),
                format!("progress-{name}-{}", report.id),
            ));
        }
        let summary = view.text.or_else(|| report.excerpt()).unwrap_or_default();
        parts.push(if summary.is_empty() {
            title.to_owned()
        } else {
            format!("{title}\n\n{summary}")
        });
        task_keys.push(task.key.as_str());
    }
    let joined = parts.join("\n\n");
    let mut section = local_section(
        panel,
        scoped,
        &format!("progress-{name}"),
        label_key,
        &joined,
        false,
        all_complete,
    );
    for (key, sec_id) in errors {
        section = section.child(body_status_note(BodyStatus::Error, key, &sec_id, scoped));
    }
    if let Some(links) = task_links_row(
        snapshot,
        mission_id,
        scoped,
        &format!("progress-{name}"),
        &task_keys,
    ) {
        section = section.child(links);
    }
    section
}

pub(super) fn task_display_name(task: &Task) -> &str {
    if task.title.is_empty() {
        task.key.as_str()
    } else {
        task.title.as_str()
    }
}

pub(super) fn reader_task_link<S: 'static>(
    label: &str,
    key: String,
    mission_id: &str,
    // A link to a step the plan no longer has is disabled.
    target: Option<&Task>,
    task_key: &str,
    scoped: &Scoped<S>,
) -> El {
    let mid = mission_id.to_owned();
    let tid = target.map(|t| t.id.clone());
    let tkey = task_key.to_owned();
    let target_is_sub = target.is_some_and(|t| t.is_sub_mission());
    let target_child = target.and_then(|t| t.child_mission_id()).map(str::to_owned);
    let owner = scoped.clone();
    mtheme::reader_task_link(label, tid.is_none(), move |s: &mut S, tx: &mut Tx| {
        if let (Some(tid), Some(p)) = (&tid, owner.get(s)) {
            if p.reader.is_graph_open() {
                let next = if target_is_sub {
                    super::workflow::WorkflowSelection::SubMission {
                        mission_id: mid.clone(),
                        step_key: tkey.clone(),
                        child_id: target_child.clone(),
                    }
                } else {
                    super::workflow::WorkflowSelection::Task {
                        mission_id: mid.clone(),
                        task_key: tkey.clone(),
                    }
                };
                p.reader.workflow.set_selection(Some(next));
                p.reader.workflow.graph_mut().select_node(None);
                p.reader.clear_disclosures();
                p.acknowledge_task(&mid, tid, &tkey);
                p.sync_workflow_now();
                p.wake();
                tx.instant();
                return;
            }
            if p.selected.as_deref() != Some(mid.as_str()) {
                p.select_mission(&mid);
            }
            p.selected_task = Some(SelectedTask {
                mission_id: mid.clone(),
                task_id: tid.clone(),
                task_key: tkey.clone(),
            });
            p.acknowledge_task(&mid, tid, &tkey);
            p.reader.open_task(mid.clone(), tid.clone(), tkey.clone());
            tx.focus("mission-reader-close", tx.focus_visible());
            p.wake();
        }
    })
    .key(key)
}

pub(super) fn task_links_row<S: 'static>(
    snapshot: &Snapshot,
    mission_id: &str,
    scoped: &Scoped<S>,
    prefix: &str,
    keys: &[&str],
) -> Option<El> {
    let mut seen = HashSet::new();
    let mut buttons = Vec::new();
    for &key in keys {
        if !seen.insert(key) {
            continue;
        }
        let Some(target) = snapshot.tasks.find_by_key(key) else {
            continue;
        };
        buttons.push(reader_task_link(
            task_display_name(target),
            format!("mission-reader-{prefix}-{key}"),
            mission_id,
            Some(target),
            key,
            scoped,
        ));
    }
    if buttons.is_empty() {
        return None;
    }
    let mut row = layout::action_row();
    for btn in buttons {
        row = row.child(btn);
    }
    Some(row)
}

pub(super) fn task_status_label_key(task: &Task) -> &'static str {
    match task.status {
        TaskStatus::Blocked => "missions.control.task.status.blocked",
        TaskStatus::Ready => "missions.control.task.status.ready",
        TaskStatus::Dispatching => "missions.control.task.status.dispatching",
        TaskStatus::Completed => "missions.control.task.status.completed",
        TaskStatus::NeedsInput => "missions.progress.obstacle",
        TaskStatus::Failed => "missions.control.task.status.failed",
        TaskStatus::Withdrawn => "missions.control.task.status.superseded",
    }
}
