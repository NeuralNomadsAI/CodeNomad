use super::{
    DetailRead, TaskStatus, Window,
    directory::{PageRead, Source, Verified, panel_id},
};
use crate::{backend::Backend, history::Result};
use serde::{Deserialize, de::IgnoredAny};
use serde_json::json;
use std::collections::HashSet;

#[derive(Debug, Deserialize)]
#[serde(from = "Row")]
pub struct TaskMark {
    pub id: String,
    pub key: String,
    pub status: TaskStatus,
    pub updated_at: f64,
    pub actor_session_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Row {
    id: String,
    key: String,
    status: TaskStatus,
    updated_at: f64,
    actor_session_id: Option<String>,
    // Always answered null, and read by older applications.
    #[serde(default, rename = "replacedByTaskKey")]
    _replaced_by_task_key: IgnoredAny,
}

impl From<Row> for TaskMark {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            key: row.key,
            status: row.status,
            updated_at: row.updated_at,
            actor_session_id: row.actor_session_id,
        }
    }
}

impl TaskMark {
    pub fn live(&self) -> bool {
        !matches!(
            self.status,
            TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Withdrawn
        )
    }

    fn valid(&self, through: f64) -> bool {
        let task_key = |key: &str| (1..=64).contains(&key.encode_utf16().count());
        panel_id(&self.id)
            && task_key(&self.key)
            && self.updated_at.is_finite()
            && (0.0..=through).contains(&self.updated_at)
            && self.actor_session_id.as_deref().is_none_or(panel_id)
    }
}

pub struct TaskMarks {
    pub revision: u64,
    pub through: f64,
    pub window: Window,
    pub tasks: Vec<TaskMark>,
}

impl Backend {
    pub fn mission_task_marks(
        &self,
        project: &str,
        mission: &str,
        offset: u64,
        order: Option<&str>,
    ) -> Result<DetailRead<TaskMarks>> {
        if !panel_id(mission) {
            return Err("invalid Mission task marks selector".into());
        }
        Ok(DetailRead {
            read: PageRead::new(
                self,
                Some(project),
                Source::TaskMarks,
                Some(mission),
                offset,
                order,
                false,
                json!({"source": "task-marks", "missionID": mission}),
            )?,
            decode: Box::new(decode),
        })
    }
}

fn decode(page: Verified) -> Result<TaskMarks> {
    let through = page
        .task_marks_through
        .ok_or("missing Mission task marks watermark")?;
    let mut tasks: Vec<TaskMark> = Vec::with_capacity(page.rows.len());
    let mut ids = HashSet::new();
    let mut keys = HashSet::new();
    for row in &page.rows {
        tasks.push(serde_json::from_str(row)?);
    }
    if tasks
        .iter()
        .any(|task| !task.valid(through) || !ids.insert(&task.id) || !keys.insert(&task.key))
        || tasks.windows(2).any(|pair| {
            !pair[0].live() && (pair[1].live() || pair[1].updated_at > pair[0].updated_at)
        })
    {
        return Err("invalid Mission task marks".into());
    }
    Ok(TaskMarks {
        through,
        revision: page.revision.ok_or("missing Mission task marks revision")?,
        window: page.window.ok_or("missing Mission task marks window")?,
        tasks,
    })
}
