use super::{DetailRead, MapHeader, SAFE, TaskStatus, TaskWindow, invalid, units, valid_bodies};
use crate::{
    backend::Backend,
    history::Result,
    missions::{
        attention,
        codec::{RevisionChanged, decode_row},
        directory::{DirectoryChanged, PageRead, Source, panel_id},
    },
};
use serde_json::json;
use std::collections::{HashMap, HashSet};

impl Backend {
    pub fn mission_task_window(
        &self,
        project: &str,
        header: &MapHeader,
        offset: u64,
    ) -> Result<DetailRead<TaskWindow>> {
        if offset > SAFE {
            return invalid();
        }
        task_read(self, project, header, TaskQuery::Window(offset))
    }

    pub fn mission_task_pins(
        &self,
        project: &str,
        header: &MapHeader,
    ) -> Result<DetailRead<TaskWindow>> {
        task_read(
            self,
            project,
            header,
            TaskQuery::Pins {
                ids: header.tasks.pins.clone(),
                reports: header.tasks.report_pins.clone(),
            },
        )
    }

    pub fn mission_task_lookup(
        &self,
        project: &str,
        header: &MapHeader,
        task_id: Option<&str>,
        task_key: Option<&str>,
    ) -> Result<DetailRead<TaskWindow>> {
        let query = match (
            task_id.filter(|s| !s.is_empty()),
            task_key.filter(|s| !s.is_empty()),
        ) {
            (Some(id), _) if panel_id(id) => TaskQuery::LookupId(id.to_owned()),
            (None, Some(key)) if panel_id(key) && units(key) <= 64 => {
                TaskQuery::LookupKey(key.to_owned())
            }
            _ => return invalid(),
        };
        task_read(self, project, header, query)
    }

    pub fn mission_task_attention(
        &self,
        project: &str,
        header: &MapHeader,
        offset: u64,
    ) -> Result<DetailRead<TaskWindow>> {
        if offset > SAFE
            || header
                .tasks
                .page
                .attention
                .as_ref()
                .is_none_or(|a| offset >= a.omitted)
        {
            return invalid();
        }
        task_read(self, project, header, TaskQuery::Attention(offset))
    }
}

enum TaskQuery {
    Window(u64),
    Attention(u64),
    Pins {
        ids: Vec<String>,
        reports: Vec<String>,
    },
    LookupId(String),
    LookupKey(String),
}

fn task_read(
    backend: &Backend,
    project: &str,
    header: &MapHeader,
    query: TaskQuery,
) -> Result<DetailRead<TaskWindow>> {
    let mission = &header.root.id;
    let order = header.tasks.page.order.clone();
    let revision = header.root.revision;
    let total = header.tasks.page.total;
    let reports = header.tasks.page.reports;
    let counts = header.tasks.page.counts.clone();
    let task = match &query {
        TaskQuery::Pins { ids, reports } => {
            json!({"missionID":mission,"order":order,"ids":ids,"reportIds":reports})
        }
        TaskQuery::LookupId(id) => json!({"missionID":mission,"order":order,"ids":[id]}),
        TaskQuery::LookupKey(key) => json!({"missionID":mission,"order":order,"keys":[key]}),
        TaskQuery::Attention(offset) => {
            json!({"missionID":mission,"order":order,"attention":offset})
        }
        TaskQuery::Window(offset) => json!({"missionID":mission,"order":order,"offset":offset}),
    };
    let read = PageRead::selected(
        backend,
        project,
        Source::Tasks,
        mission,
        json!({"source":"tasks","task":task}),
    )?;
    let base = header.tasks.page.attention.clone();
    let excluded = header.tasks.pins.clone();
    Ok(DetailRead {
        read,
        decode: Box::new(move |page| {
            if page.revision != Some(revision) {
                return Err(RevisionChanged(page.revision.ok_or("missing task revision")?).into());
            }
            let row: TaskWindow = decode_row(&page)?;
            if row.task_page.order != order {
                return Err(DirectoryChanged.into());
            }
            let attention = matches!(query, TaskQuery::Attention(_));
            if row.task_page.total != total
                || row.task_page.reports != reports
                || row.task_page.counts != counts
                || !valid_tasks(&row, &query)
                || attention && !attention::matches_page(base.as_ref(), &row, &excluded)
            {
                return invalid();
            }
            Ok(row)
        }),
    })
}

fn valid_tasks(row: &TaskWindow, query: &TaskQuery) -> bool {
    let page = &row.task_page;
    let (offset, named, attention) = match query {
        TaskQuery::Window(offset) => (*offset, false, None),
        TaskQuery::Attention(offset) => (0, true, Some(*offset)),
        TaskQuery::Pins { .. } | TaskQuery::LookupId(_) | TaskQuery::LookupKey(_) => {
            (0, true, None)
        }
    };
    if !page.valid(offset, named)
        || !page.valid_attention(attention)
        || row.tasks.len() > 50
        || row.reports.len() > 200
        || row.reports.len() as u64 > page.reports
    {
        return false;
    }
    if matches!(query, TaskQuery::Window(_)) && row.tasks.len() as u64 != page.end - page.offset {
        return false;
    }
    let mut ids = HashSet::new();
    let mut keys = HashSet::new();
    let mut positions = HashSet::new();
    let mut statuses = HashMap::new();
    let reports: HashMap<_, _> = row
        .reports
        .iter()
        .map(|report| (&report.id, report))
        .collect();
    let named_reports = |id: &String| match query {
        TaskQuery::Pins { reports, .. } => reports.contains(id),
        _ => false,
    };
    if reports.len() != row.reports.len() || row.reports.iter().any(|report| !report.valid()) {
        return false;
    }
    for task in &row.tasks {
        let count = statuses.entry(task.status).or_insert(0u64);
        *count += 1;
        let own = row
            .reports
            .iter()
            .filter(|report| report.task_key == task.key);
        let late = task.late_report_count();
        if ![task.id.as_str(), task.key.as_str(), task.role()]
            .into_iter()
            .all(panel_id)
            || units(&task.title) > 240
            || task.created_at > SAFE
            || task.updated_at() > SAFE
            || task.dependents() > page.total
            || !valid_bodies(&task.bodies)
            || task.extra.contains_key("brief")
            || !ids.insert(&task.id)
            || !keys.insert(&task.key)
            || !positions.insert(task.order)
            || task.order >= page.total
            || task.blocked_by.len() > 24
            || task.blocked_by.iter().any(|id| !panel_id(id))
            || task.report_count > page.reports
            || late > task.report_count
            || late < task.late_reports().len() as u64
            || task.late_reports().len() > 1
            || own.clone().count() as u64 > task.report_count
            || own
                .clone()
                .filter(|report| !named_reports(&report.id))
                .count()
                > 3
            || task
                .report()
                .into_iter()
                .chain(task.late_reports())
                .any(|nested| {
                    nested.task_key != task.key
                        || !nested.valid()
                        || reports
                            .get(&nested.id)
                            .is_none_or(|top| !top.same_compact_report(nested))
                })
            || *count > page.counts.get(&task.status).copied().unwrap_or(0)
            || match query {
                TaskQuery::Pins { ids, .. } => {
                    !ids.contains(&task.id) && !own.clone().any(|report| named_reports(&report.id))
                }
                TaskQuery::LookupId(id) => &task.id != id,
                TaskQuery::LookupKey(key) => &task.key != key,
                TaskQuery::Attention(_) => {
                    task.order < 50
                        || !(matches!(task.status, TaskStatus::NeedsInput | TaskStatus::Failed)
                            || own.clone().any(|report| {
                                report
                                    .extra
                                    .get("notificationStatus")
                                    .is_some_and(|value| value == "pending")
                            })
                            || task.missing_report())
                }
                TaskQuery::Window(_) => !(page.offset..page.end).contains(&task.order),
            }
        {
            return false;
        }
    }
    row.reports
        .iter()
        .all(|report| keys.contains(&report.task_key) || named_reports(&report.id))
}
