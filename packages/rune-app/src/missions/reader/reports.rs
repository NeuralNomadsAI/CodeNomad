use super::super::detail::Snapshot;
use codenomad_client::missions::{Report, ReportOutcome, Status, Task, TaskStatus};
use std::collections::HashMap;

/// Authoritative current report for a task, matching Solid's `missionTaskReport` and resolving
/// body descriptors from `Snapshot::reports` (where the compact map projection stores them).
pub(super) fn current_task_report<'a>(
    snapshot: &'a Snapshot,
    task: &'a Task,
) -> Option<&'a Report> {
    let nested = task.report()?;
    if nested.is_late() || nested.task_key != task.key {
        return None;
    }
    let expected = match nested.outcome {
        ReportOutcome::Progress => TaskStatus::Dispatching,
        ReportOutcome::Completed => TaskStatus::Completed,
        ReportOutcome::Blocked => TaskStatus::NeedsInput,
        ReportOutcome::Failed => TaskStatus::Failed,
    };
    if task.status != expected {
        return None;
    }
    snapshot
        .report(&nested.id)
        .filter(|top| top.task_key == task.key && top.same_compact_report(nested))
        .or(Some(nested))
}

/// Retained non-current reports for a task (late or superseded attempts), newest first.
pub(super) fn task_history_reports<'a>(snapshot: &'a Snapshot, task: &'a Task) -> Vec<&'a Report> {
    let current_id = current_task_report(snapshot, task).map(|report| report.id.as_str());
    let mut by_id: HashMap<&str, &'a Report> = HashMap::new();
    for report in snapshot.task_reports(&task.key) {
        if Some(report.id.as_str()) != current_id {
            by_id.insert(report.id.as_str(), report);
        }
    }
    for nested in task.report().into_iter().chain(task.late_reports()) {
        if nested.task_key == task.key && Some(nested.id.as_str()) != current_id {
            by_id.entry(nested.id.as_str()).or_insert_with(|| {
                snapshot
                    .report(&nested.id)
                    .filter(|top| top.task_key == task.key && top.same_compact_report(nested))
                    .unwrap_or(nested)
            });
        }
    }
    let mut list: Vec<&'a Report> = by_id.into_values().collect();
    list.sort_unstable_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    list
}

/// Overview fallback when a Mission has neither a final summary nor a briefing: top 3 recorded
/// completed task results and (when active) top 3 open obstacles.
pub(super) fn overview_progress<'a>(
    snapshot: &'a Snapshot,
) -> (Vec<(&'a Task, &'a Report)>, Vec<(&'a Task, &'a Report)>) {
    let mut recorded = Vec::new();
    let mut blockers = Vec::new();
    for task in snapshot.tasks.iter() {
        if task.status == TaskStatus::Withdrawn {
            continue;
        }
        let Some(report) = current_task_report(snapshot, task) else {
            continue;
        };
        if report.outcome == ReportOutcome::Completed {
            recorded.push((task, report));
        } else if snapshot.header.root.status == Status::Active
            && matches!(task.status, TaskStatus::NeedsInput | TaskStatus::Failed)
        {
            blockers.push((task, report));
        }
    }
    recorded.sort_unstable_by(|a, b| {
        b.1.created_at
            .cmp(&a.1.created_at)
            .then_with(|| a.0.order.cmp(&b.0.order))
    });
    (
        recorded.into_iter().take(3).collect(),
        blockers.into_iter().take(3).collect(),
    )
}
