use super::{
    super::{
        detail::Snapshot,
        directory::{Panel, SelectedTask},
    },
    BodyStatus, overview_progress,
    sections::{body_status_note, local_section, local_section_body, remote_section},
    view::Scoped,
};
use crate::strings::t;
use codenomad_client::{
    missions::{ActorState, BriefingDoc, BriefingItem, ContentSelector, Report, Task, TaskStatus},
    session_goal::{Action as GoalAction, GoalStatus},
};
use rune::{El, Tx};
use rune_theme_codenomad::{
    layout,
    missions::{self as mtheme, StatusTone},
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
    if root.coordinator_goal()
        && let Some(goal_el) = coordinator_goal_line(panel, scoped)
    {
        body = body.child(goal_el);
    }
    let has_summary = root.body("summary").is_some_and(|b| b.characters > 0);
    let has_briefing = !has_summary && root.body("briefing").is_some_and(|b| b.characters > 0);

    if has_briefing {
        let selector = ContentSelector::mission("briefing");
        let view = panel.reader.body_view(project_id, mission_id, &selector);
        let key = (project_id.to_owned(), mission_id.to_owned(), selector);
        if let Some(loaded) = view.body
            && loaded.utf16_len >= loaded.characters
            && let Ok(doc) = serde_json::from_str::<BriefingDoc>(&loaded.text)
        {
            let stale = (root.revision > doc.based_on_revision.saturating_add(1))
                .then(|| t("missions.briefing.changed"));
            let mut groups = Vec::new();
            if !doc.summary.is_empty() {
                groups.push(local_section(
                    panel,
                    scoped,
                    "briefing-summary",
                    "missions.control.summary",
                    &doc.summary,
                    false,
                    true,
                ));
            }
            for (name, label, glyph, tone, items) in [
                (
                    "achieved",
                    "missions.briefing.achieved",
                    &mtheme::CHECK_CIRCLE,
                    StatusTone::Completed,
                    &doc.achieved,
                ),
                (
                    "ongoing",
                    "missions.briefing.ongoing",
                    &mtheme::PLAY,
                    StatusTone::Running,
                    &doc.ongoing,
                ),
                (
                    "obstacles",
                    "missions.briefing.obstacles",
                    &mtheme::ALERT_CIRCLE,
                    StatusTone::Blocked,
                    &doc.obstacles,
                ),
                (
                    "next",
                    "missions.briefing.next",
                    &mtheme::CIRCLE_DOT,
                    StatusTone::Prepared,
                    &doc.next,
                ),
            ] {
                if let Some(el) = briefing_section(panel, snapshot, mission_id, scoped, name, items)
                {
                    groups.push(mtheme::briefing_group(t(label), glyph, tone, el));
                }
            }
            if view.status == BodyStatus::Error {
                groups.push(body_status_note(BodyStatus::Error, key, "briefing", scoped));
            }
            body = body.child(mtheme::briefing_card(
                t("missions.briefing.title"),
                stale,
                groups,
            ));
        } else {
            body = body.child(body_status_note(view.status, key, "briefing", scoped));
        }
    } else if has_summary {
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
        let complete = view
            .body
            .filter(|b| b.utf16_len >= b.characters)
            .map(|b| b.text.as_str());
        if report.body("summary").is_some_and(|b| b.characters > 0) && complete.is_none() {
            all_complete = false;
        }
        if view.status == BodyStatus::Error {
            errors.push((
                (project_id.to_owned(), mission_id.to_owned(), selector),
                format!("progress-{name}-{}", report.id),
            ));
        }
        let summary = complete.or_else(|| report.excerpt()).unwrap_or_default();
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

fn briefing_section<S: 'static>(
    panel: &Panel,
    snapshot: &Snapshot,
    mission_id: &str,
    scoped: &Scoped<S>,
    name: &str,
    items: &[BriefingItem],
) -> Option<El> {
    let lines: Vec<&str> = items
        .iter()
        .map(|item| item.text.as_str())
        .filter(|text| !text.is_empty())
        .collect();
    if lines.is_empty() {
        return None;
    }
    let joined = lines.join("\n\n");
    let mut section = local_section_body(
        panel,
        scoped,
        &format!("briefing-{name}"),
        &joined,
        false,
        true,
    );
    let keys: Vec<&str> = items
        .iter()
        .flat_map(|item| item.task_keys.iter().map(String::as_str))
        .collect();
    if let Some(links) = task_links_row(
        snapshot,
        mission_id,
        scoped,
        &format!("briefing-{name}"),
        &keys,
    ) {
        section = section.child(links);
    }
    Some(section)
}

pub(super) fn task_links_row<S: 'static>(
    snapshot: &Snapshot,
    mission_id: &str,
    scoped: &Scoped<S>,
    prefix: &str,
    keys: &[&str],
) -> Option<El> {
    let has_offpage = snapshot.tasks.len() < snapshot.header.tasks.page.total;
    let mut seen = HashSet::new();
    let mut buttons = Vec::new();
    for &key in keys {
        if !seen.insert(key) {
            continue;
        }
        let target = snapshot.tasks.find_by_key(key);
        if target.is_none() && !has_offpage {
            continue;
        }
        let label = target
            .map(|task| {
                if task.title.is_empty() {
                    task.key.as_str()
                } else {
                    task.title.as_str()
                }
            })
            .unwrap_or(key);
        let mid = mission_id.to_owned();
        let tid = target.map(|t| t.id.clone());
        let tkey = key.to_owned();
        let owner = scoped.clone();
        buttons.push(
            layout::button_tx(label, false, move |s: &mut S, tx: &mut Tx| {
                if let Some(p) = owner.get(s) {
                    if let Some(tid) = &tid {
                        p.selected_task = Some(SelectedTask {
                            mission_id: mid.clone(),
                            task_id: tid.clone(),
                            task_key: tkey.clone(),
                        });
                        p.detail.cancel_lookup();
                        p.acknowledge_task(&mid, tid, &tkey);
                        p.reader.open_task(mid.clone(), tid.clone(), tkey.clone());
                        tx.focus("mission-reader-close", tx.focus_visible());
                    } else {
                        p.reader.request_task_lookup(mid.clone(), tkey.clone());
                    }
                    p.wake();
                }
            })
            .key(format!("mission-reader-{prefix}-{key}")),
        );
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
    if task.replaced_by_task_key().is_some() || task.status == TaskStatus::Withdrawn {
        return "missions.control.task.status.superseded";
    }
    match task.status {
        TaskStatus::Blocked => "missions.control.task.status.blocked",
        TaskStatus::Ready => "missions.control.task.status.ready",
        TaskStatus::Dispatching => "missions.control.task.status.dispatching",
        TaskStatus::Queued => "missions.control.task.status.queued",
        TaskStatus::Completed => "missions.control.task.status.completed",
        TaskStatus::NeedsInput => "missions.progress.obstacle",
        TaskStatus::Failed => "missions.control.task.status.failed",
        TaskStatus::Withdrawn => "missions.control.task.status.superseded",
    }
}

pub(super) fn actor_activity_label_key(state: Option<ActorState>) -> &'static str {
    match state {
        Some(ActorState::Running) => "missions.control.activity.state.running",
        Some(ActorState::Queued) => "missions.control.activity.state.queued",
        Some(ActorState::Background) => "missions.control.activity.state.background",
        Some(ActorState::Permission) => "missions.control.activity.state.permission",
        Some(ActorState::Form) => "missions.control.activity.state.form",
        Some(ActorState::IdleWithoutReport) => {
            "missions.control.activity.state.idle-without-report"
        }
        Some(ActorState::Missing) => "missions.control.activity.state.missing",
        Some(ActorState::Unknown) | None => "missions.control.activity.state.unknown",
    }
}
