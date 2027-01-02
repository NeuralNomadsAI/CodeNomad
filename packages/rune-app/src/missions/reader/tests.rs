mod body_fetching;
mod coordinator_goals;
mod node_view;
mod runtime_views;
mod workflow_actions;

use crate::{
    files::test_http::Http,
    missions::{detail::Snapshot, directory::Panel},
};
use codenomad_client::{
    backend::Backend,
    missions::{MapHeader, MissionMap, Report, Task},
};
use rune::edit::TextEdit;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    ops::{Deref, DerefMut},
    sync::Arc,
};

pub(super) struct TestState {
    pub(super) panel: Panel,
    pub(super) answered: Vec<codenomad_client::missions::RequestIdentity>,
    fallback: TextEdit,
}

impl TestState {
    pub(super) fn new(panel: Panel) -> Self {
        Self {
            panel,
            answered: Vec::new(),
            fallback: TextEdit::new(""),
        }
    }

    pub(super) fn owner(s: &mut Self) -> (Option<&mut Panel>, &mut TextEdit) {
        (Some(&mut s.panel), &mut s.fallback)
    }
}

impl Deref for TestState {
    type Target = Panel;

    fn deref(&self) -> &Self::Target {
        &self.panel
    }
}

impl DerefMut for TestState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.panel
    }
}

pub(super) fn header_with_reports(
    mission_id: &str,
    revision: u64,
    bodies: Value,
    tasks: Vec<Task>,
    reports: Vec<Report>,
) -> Snapshot {
    let header: MapHeader = serde_json::from_value(json!({
        "root": {
            "id": mission_id,
            "projectID": "project",
            "projectCanonical": "/fixture",
            "title": "Fixture Mission",
            "excerpt": "Fixture excerpt",
            "template": "custom",
            "status": "active",
            "openPass": true,
            "coordinatorSessionId": "ses_fixture",
            "revision": revision,
            "bodies": bodies,
        }
    }))
    .unwrap();
    Snapshot::new(MissionMap {
        header,
        tasks,
        reports,
        through: 1.0,
    })
}

pub(super) fn header_with(
    mission_id: &str,
    revision: u64,
    bodies: Value,
    tasks: Vec<Task>,
) -> Snapshot {
    header_with_reports(mission_id, revision, bodies, tasks, vec![])
}

/// A step and its current result, which the Mission also lists among its results.
pub(super) fn task_and_report(
    id: &str,
    key: &str,
    title: &str,
    status: &str,
    outcome: &str,
    blocked_by: &[&str],
    order: u64,
) -> (Task, Report) {
    let report = json!({
        "id": format!("rep_{id}"),
        "taskKey": key,
        "sessionId": "ses_task",
        "outcome": outcome,
        "excerpt": format!("Excerpt for {key}"),
        "createdAt": 2,
        "bodies": {
            "summary": { "characters": 11 },
            "evidence": { "characters": 17 },
            "next": { "characters": 12 },
            "artifact": { "characters": 23 }
        }
    });
    let task: Task = serde_json::from_value(json!({
        "id": id,
        "key": key,
        "title": title,
        "role": "specialist",
        "status": status,
        "blockedBy": blocked_by,
        "order": order,
        "createdAt": 1,
        "updatedAt": 1,
        "dependents": 0,
        "reportCount": 1,
        "outstandingExecution": false,
        "bodies": {
            "brief": { "characters": 12 }
        },
        "report": report
    }))
    .unwrap();
    (task, serde_json::from_value(report).unwrap())
}

pub(super) fn query_params(header: &str) -> HashMap<String, String> {
    let path = header
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or_default();
    let Some((_, query)) = path.split_once('?') else {
        return HashMap::new();
    };
    reqwest::Url::parse(&format!("http://fixture.invalid/?{query}"))
        .map(|url| url.query_pairs().into_owned().collect())
        .unwrap_or_default()
}

pub(super) async fn spawn_http(
    handler: impl Fn(HashMap<String, String>) -> (u16, Value) + Send + Sync + 'static,
) -> Backend {
    let http = Http::new().await;
    let mut backend = http.backend.clone();
    backend.workspace = "project".into();
    let handler = Arc::new(handler);
    crate::platform::spawn(async move {
        loop {
            let req = http.accept().await;
            let params = query_params(&req.header);
            let (status, body) = handler(params);
            let _ = req.try_reply(status, body).await;
        }
    });
    backend
}

/// What the text read answers.
pub(super) fn text_reply(revision: u64, content: impl Into<Value>) -> (u16, Value) {
    let content: Value = content.into();
    (200, json!({ "revision": revision, "content": content }))
}
