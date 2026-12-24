mod body_fetching;
mod coordinator_goals;
mod node_view;
mod runtime_views;

use crate::{files::test_http::Http, missions::detail::Snapshot};
use codenomad_client::{
    backend::Backend,
    missions::{MapHeader, MissionMap, Report, Task},
};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc};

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

#[allow(clippy::too_many_arguments)]
pub(super) fn slice_reply(
    revision: u64,
    kind: &str,
    field: &str,
    extra_sel: Value,
    digest: &str,
    full: &str,
    offset: usize,
    chunk: usize,
    json_body: bool,
) -> (u16, Value) {
    let units: Vec<u16> = full.encode_utf16().collect();
    let total = units.len();
    let end = (offset + chunk).min(total);
    let text = String::from_utf16(&units[offset..end]).unwrap();
    let next = (end < total).then_some(end);
    let mut content = serde_json::Map::new();
    content.insert("kind".into(), json!(kind));
    content.insert("field".into(), json!(field));
    if let Some(map) = extra_sel.as_object() {
        for (k, v) in map {
            content.insert(k.clone(), v.clone());
        }
    }
    content.insert("digest".into(), json!(digest));
    content.insert("offset".into(), json!(offset));
    content.insert("characters".into(), json!(total));
    content.insert("json".into(), json!(json_body));
    content.insert("text".into(), json!(text));
    if let Some(next) = next {
        content.insert("next".into(), json!(next));
    }
    (
        200,
        json!({
            "available": true,
            "version": 1,
            "projectID": "project",
            "missionID": "msn_1",
            "revision": revision,
            "content": content,
        }),
    )
}
