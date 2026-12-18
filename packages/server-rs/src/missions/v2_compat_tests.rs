use super::*;

#[path = "bridge_tests.rs"]
mod bridge;
#[path = "v2_compat_tests/calendar_projection.rs"]
mod calendar_projection;
#[path = "v2_compat_tests/calendar_save.rs"]
mod calendar_save;
#[path = "completion_sequence_tests.rs"]
mod completion_sequence;
#[path = "v2_compat_tests/panel_and_lifecycle.rs"]
mod panel_and_lifecycle;
#[path = "v2_compat_tests/reports_and_content.rs"]
mod reports_and_content;

fn parent_doc() -> Value {
    json!({
        "version": 3,
        "id": "msn_root",
        "projectID": "proj_1",
        "projectCanonical": "/repo",
        "parentID": Value::Null,
        "rootID": "msn_root",
        "title": "Root Mission",
        "objective": "Ship recursive missions",
        "notes": "Keep wire contracts strict",
        "template": "delivery",
        "status": "running",
        "sessionID": "ses_root",
        "autoReport": true,
        "revision": 4,
        "createdAt": 1000,
        "updatedAt": 2000,
        "nodes": [
            {
                "id": "node_task_1",
                "key": "api",
                "kind": "task",
                "title": "Implement API",
                "brief": "Wire endpoints",
                "role": "developer",
                "status": "completed",
                "blockedBy": [],
                "sessionID": "ses_worker_1",
                "summary": "Implemented routes",
                "createdAt": 1100,
                "updatedAt": 1500
            },
            {
                "id": "node_sub_1",
                "key": "sub-ui",
                "kind": "mission",
                "title": "Child UI Mission",
                "brief": "Deliver recursive UI",
                "role": "worker",
                "status": "running",
                "blockedBy": ["api"],
                "childMissionID": "msn_child",
                "sessionID": "ses_child_coord",
                "createdAt": 1200,
                "updatedAt": 1900
            }
        ],
        "schedules": []
    })
}

fn child_draft_doc() -> Value {
    json!({
        "version": 3,
        "id": "msn_child",
        "projectID": "proj_1",
        "projectCanonical": "/repo",
        "parentID": "msn_root",
        "rootID": "msn_root",
        "title": "Child UI Mission",
        "objective": "Build tree navigation",
        "template": "custom",
        "status": "draft",
        "sessionID": Value::Null,
        "revision": 1,
        "createdAt": 1200,
        "updatedAt": 1900,
        "nodes": [],
        "schedules": [
            {
                "id": "sch_0",
                "name": "Morning",
                "kind": "prompt",
                "enabled": true,
                "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" },
                "automationID": "aut_child_0"
            }
        ]
    })
}
