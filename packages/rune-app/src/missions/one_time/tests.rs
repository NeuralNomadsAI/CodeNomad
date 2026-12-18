mod creation;
mod delete;
mod edit;
mod editor_views;

use crate::{files::test_http::Http, missions::directory::Panel, platform::reads::Reads};
use codenomad_client::missions::{MapHeader, RunState, Status, Summary, Template, content_digest};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

fn make_panel(http: &Http) -> Panel {
    let mut backend = http.backend.clone();
    backend.workspace = "fixture".into();
    let woken = Arc::new(AtomicBool::new(false));
    Panel::new(
        backend,
        Some("project".into()),
        Reads::default(),
        Arc::new(move || woken.store(true, Ordering::Relaxed)),
    )
}

fn summary(id: &str, title: &str, revision: u64) -> Summary {
    Summary {
        id: id.into(),
        parent_id: None,
        root_id: None,
        title: Some(title.into()),
        objective: "Ship parity".into(),
        status: Status::Active,
        run_state: Some(RunState::Running),
        coordinator_session_id: "ses_coord".into(),
        actor_count: 1,
        updated_at: 1000.0,
        revision,
        finish_sequence: None,
        task_count: Some(1),
    }
}

fn detail_snapshot(
    id: &str,
    project_id: &str,
    title: &str,
    revision: u64,
    notes: Option<&str>,
) -> crate::missions::detail::Snapshot {
    let mut bodies = json!({
        "objective": { "characters": 23, "digest": content_digest("Full editable objective") }
    });
    if let Some(notes) = notes {
        bodies["notes"] = json!({
            "characters": notes.encode_utf16().count(), "digest": content_digest(notes)
        });
    }
    let header: MapHeader = serde_json::from_value(json!({
        "root": {
            "version": 1,
            "id": id,
            "projectID": project_id,
            "projectCanonical": "/fixture",
            "title": title,
            "excerpt": title,
            "template": "custom",
            "status": "active",
            "runState": "running",
            "edit": {"title":title,"parentID":"msn_parent","status":"running","inProgress":true,
                "launch":{"when":[{"kind":"cron","expression":"0 9 * * *","zone":"UTC"}]}},
            "coordinatorSessionId": "ses_coord",
            "revision": revision,
            "createdAt": 1,
            "updatedAt": 2,
            "historyTruncated": false,
            "bodies": bodies
        },
        "collections": {},
        "tasks": {"page": {"order": "", "offset": 0, "end": 0, "total": 0, "counts": {}, "reports": 0}, "pins": [], "reportPins": [], "version": ""}
    }))
    .unwrap();
    crate::missions::detail::Snapshot {
        header,
        tasks: std::rc::Rc::new(crate::missions::task_rows::TaskRows::new(vec![])),
        reports: Default::default(),
        end: 0,
        attention_end: 0,
    }
}

async fn poll_until(panel: &mut Panel, predicate: impl Fn(&Panel) -> bool) {
    for _ in 0..80 {
        panel.poll();
        if predicate(panel) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("condition not reached within timeout");
}

/// Answers the preferences read every deletion send starts with.
async fn answer_prefs(http: &Http, panel: &mut Panel, delete_sessions: bool) {
    let req = http.accept().await;
    assert!(
        req.header.starts_with("GET /api/storage/config/ui "),
        "unexpected prefs req: {}",
        req.header
    );
    req.reply(
        200,
        json!({ "settings": { "missionDeleteSessions": delete_sessions } }),
    )
    .await;
    poll_until(panel, |p| !p.one_time.prefs_loading).await;
}

fn edit_panel(http: &Http) -> Panel {
    let mut panel = make_panel(http);
    panel.one_time.open_edit(
        &panel.backend,
        &panel.reads,
        &panel.wake,
        "project",
        "msn_1",
        "Alpha",
        4,
        Template::Custom,
        false,
        false,
        false,
    );
    panel
}
