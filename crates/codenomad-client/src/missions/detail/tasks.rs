use super::{SAFE, units, valid_bodies};
use crate::missions::{
    Attention, BodyDescriptor,
    directory::{digest_id, panel_id},
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum TaskStatus {
    Blocked,
    Ready,
    Dispatching,
    Queued,
    Completed,
    NeedsInput,
    Failed,
    Withdrawn,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub key: String,
    pub title: String,
    pub status: TaskStatus,
    pub blocked_by: Vec<String>,
    pub order: u64,
    pub report_count: u64,
    role: String,
    pub(super) created_at: u64,
    updated_at: u64,
    dependents: u64,
    outstanding_execution: bool,
    #[serde(default)]
    late_reports: Vec<Report>,
    late_report_count: Option<u64>,
    report: Option<Report>,
    #[serde(default)]
    pub(super) bodies: HashMap<String, BodyDescriptor>,
    #[serde(flatten)]
    pub(super) extra: HashMap<String, Value>,
}

impl Task {
    pub fn updated_at(&self) -> u64 {
        self.updated_at
    }

    pub fn actor_session_id(&self) -> Option<&str> {
        self.extra
            .get("actorSessionId")
            .and_then(Value::as_str)
            .filter(|id| panel_id(id))
    }

    pub fn child_mission_id(&self) -> Option<&str> {
        self.extra
            .get("childMissionID")
            .and_then(Value::as_str)
            .filter(|id| panel_id(id))
    }

    pub fn is_sub_mission(&self) -> bool {
        self.extra.get("kind").and_then(Value::as_str) == Some("mission")
            || self.child_mission_id().is_some()
    }

    pub fn role(&self) -> &str {
        &self.role
    }

    pub fn body(&self, field: &str) -> Option<&BodyDescriptor> {
        self.bodies.get(field)
    }

    pub fn report(&self) -> Option<&Report> {
        self.report.as_ref()
    }

    pub fn late_reports(&self) -> &[Report] {
        &self.late_reports
    }

    pub fn late_report_count(&self) -> u64 {
        self.late_report_count.unwrap_or(0)
    }

    pub fn dependents(&self) -> u64 {
        self.dependents
    }

    pub fn outstanding_execution(&self) -> bool {
        self.outstanding_execution
    }

    pub fn replaced_by_task_key(&self) -> Option<&str> {
        self.extra
            .get("replacedByTaskKey")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    }

    pub fn replaces_task_key(&self) -> Option<&str> {
        self.extra
            .get("replacesTaskKey")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    }

    pub fn contract_generation(&self) -> Option<u64> {
        self.extra.get("contractGeneration").and_then(Value::as_u64)
    }

    pub(in crate::missions) fn missing_report(&self) -> bool {
        let identity = |value: Option<&Value>| {
            value
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
        };
        let binding = self.extra.get("nativeBinding").is_some_and(|value| {
            value["generation"]
                .as_u64()
                .is_some_and(|n| n > 0 && n <= SAFE)
                && ["parentSessionID", "parentMessageID", "toolCallID"]
                    .iter()
                    .all(|key| identity(value.get(*key)))
        });
        identity(self.extra.get("actorSessionId"))
            && (self.outstanding_execution || identity(self.extra.get("admissionId")) || binding)
            && self.report.is_none()
            && self.late_reports.is_empty()
            && (self.outstanding_execution
                || matches!(self.status, TaskStatus::Queued | TaskStatus::Dispatching))
    }

    pub(in crate::missions) fn extra(&self, key: &str) -> &Value {
        self.extra.get(key).unwrap_or(&Value::Null)
    }
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub id: String,
    pub task_key: String,
    pub session_id: String,
    pub outcome: ReportOutcome,
    pub created_at: u64,
    #[serde(flatten)]
    pub(super) extra: HashMap<String, Value>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ReportOutcome {
    Progress,
    Completed,
    Blocked,
    Failed,
}

impl Report {
    pub fn body(&self, field: &str) -> Option<BodyDescriptor> {
        let value = self.extra.get("bodies")?.get(field)?;
        serde_json::from_value(value.clone()).ok()
    }

    pub fn excerpt(&self) -> Option<&str> {
        self.extra.get("excerpt").and_then(Value::as_str)
    }

    pub fn is_late(&self) -> bool {
        self.extra
            .get("late")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub fn delivery(&self) -> Option<&str> {
        self.extra
            .get("delivery")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    }

    pub fn native_call_generation(&self) -> Option<u64> {
        self.extra
            .get("nativeCall")
            .and_then(|value| value.get("generation"))
            .and_then(Value::as_u64)
    }

    pub(super) fn valid(&self) -> bool {
        panel_id(&self.id)
            && panel_id(&self.session_id)
            && units(&self.task_key) <= 240
            && self.created_at <= SAFE
            && self
                .extra
                .get("excerpt")
                .is_none_or(|value| value.as_str().is_some_and(|text| units(text) <= 482))
            && self.extra.get("bodies").is_none_or(|value| {
                serde_json::from_value::<HashMap<String, BodyDescriptor>>(value.clone())
                    .is_ok_and(|bodies| valid_bodies(&bodies))
            })
            && !["summary", "evidence", "next", "artifact"]
                .iter()
                .any(|key| self.extra.contains_key(*key))
    }

    pub fn same_compact_report(&self, other: &Self) -> bool {
        self.task_key == other.task_key
            && self.session_id == other.session_id
            && self.outcome == other.outcome
            && self.created_at == other.created_at
            && [
                "delivery",
                "notificationStatus",
                "late",
                "decidedBy",
                "excerpt",
                "nativeCall",
            ]
            .iter()
            .all(|key| self.extra.get(*key) == other.extra.get(*key))
    }
}

#[derive(Debug, Deserialize)]
pub struct TaskPage {
    pub order: String,
    pub offset: u64,
    pub end: u64,
    pub total: u64,
    pub(super) counts: HashMap<TaskStatus, u64>,
    pub(super) reports: u64,
    pub attention: Option<Attention>,
}

impl TaskPage {
    pub(super) fn valid(&self, offset: u64, named: bool) -> bool {
        let start = offset.min(self.total);
        digest_id(&self.order)
            && self.total <= SAFE
            && self.reports <= SAFE
            && self
                .counts
                .values()
                .try_fold(0u64, |sum, &value| sum.checked_add(value))
                == Some(self.total)
            && self.offset == start
            && self.end
                == if named {
                    0
                } else {
                    (start + 50).min(self.total)
                }
    }

    pub(super) fn valid_attention(&self, offset: Option<u64>) -> bool {
        self.attention.as_ref().map_or(offset.is_none(), |a| {
            a.valid(
                self.total,
                self.counts
                    .get(&TaskStatus::NeedsInput)
                    .copied()
                    .unwrap_or(0),
                self.counts.get(&TaskStatus::Failed).copied().unwrap_or(0),
                offset,
            )
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskWindow {
    pub task_page: TaskPage,
    pub tasks: Vec<Task>,
    pub reports: Vec<Report>,
}
