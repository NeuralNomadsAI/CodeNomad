use super::super::detail::Snapshot;
use codenomad_client::missions::{Report, ReportOutcome, Status, Task, TaskStatus};

/// Authoritative current report for a task, matching Solid's `missionTaskReport`.
pub(super) fn current_task_report(task: &Task) -> Option<&Report> {
    let report = task.report()?;
    let expected = match report.outcome {
        ReportOutcome::Progress => TaskStatus::Dispatching,
        ReportOutcome::Completed => TaskStatus::Completed,
        ReportOutcome::Blocked => TaskStatus::NeedsInput,
        ReportOutcome::Failed => TaskStatus::Failed,
    };
    (task.status == expected).then_some(report)
}

/// Retained non-current reports for a task (late or superseded attempts), newest first.
pub(super) fn task_history_reports<'a>(snapshot: &'a Snapshot, task: &Task) -> Vec<&'a Report> {
    let current_id = current_task_report(task).map(|report| report.id.as_str());
    let mut list = snapshot.task_reports(&task.key);
    list.retain(|report| Some(report.id.as_str()) != current_id);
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
        if task.retired() || task.status == TaskStatus::Withdrawn {
            continue;
        }
        let Some(report) = current_task_report(task) else {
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
