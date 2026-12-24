use super::*;
use crate::missions::{RunState, Status};
use serde_json::json;

fn step(key: &str, status: &str, changes: Value) -> Value {
    let mut step = json!({
        "id": format!("id-{key}"), "key": key, "kind": "task", "title": key, "role": "developer",
        "status": status, "blockedBy": [], "createdAt": 1, "updatedAt": 2, "texts": {}, "results": [],
    });
    for (field, value) in changes.as_object().unwrap() {
        step[field] = value.clone();
    }
    step
}

fn answer(changes: Value) -> Value {
    let mut mission = json!({
        "id": "msn_one", "parentID": null, "title": " Title ", "excerpt": "Objective",
        "status": "running", "scheduled": false, "open": true, "lastOutcome": null,
        "sessionID": "ses_coord", "revision": 7, "updatedAt": 9, "template": "delivery",
        "projectCanonical": "/repo", "texts": {"objective": 9}, "schedules": [], "control": null,
        "autonomy": {"phase": "working", "turns": 2, "tokens": 30}, "plan": [],
    });
    for (field, value) in changes.as_object().unwrap() {
        mission[field] = value.clone();
    }
    json!({"projectID": "project", "directory": "/repo", "mission": mission})
}

fn map(changes: Value) -> Result<MissionMap> {
    decode(
        serde_json::from_value(answer(changes))?,
        "project",
        "msn_one",
    )
}

#[test]
fn a_map_derives_the_header_and_steps() {
    let result = |id: &str, late: bool| {
        json!({"id": id, "sessionID": "ses_worker", "outcome": "completed", "late": late,
            "createdAt": 3, "excerpt": id, "texts": {"summary": 4}})
    };
    let read = map(json!({"plan": [
        step("api", "completed", json!({
            "sessionID": "ses_worker", "updatedAt": 12,
            "results": [result("r1", false), result("r2", false), result("r3", false), result("r4", true)],
        })),
        step("Not A Key", "pending", json!({"id": null, "blockedBy": ["api"], "role": null, "title": ""})),
        step("run", "running", json!({"kind": "mission", "childMissionID": "msn_child"})),
        step("ask", "blocked", json!({})),
        step("gone", "cancelled", json!({})),
    ]}))
    .unwrap();

    let root = &read.header.root;
    assert_eq!(
        (root.status, root.run_state),
        (Status::Active, Some(RunState::Running))
    );
    assert_eq!(root.title.as_deref(), Some("Title"));
    assert_eq!(root.body("objective").unwrap().characters, 9);
    assert_eq!(root.autonomy(), Some(("working", 2, 30)));
    let edit = root.edit_configuration().unwrap();
    assert!(edit.in_progress && !edit.has_enabled_rule && edit.launch.is_none());
    assert_eq!(edit.title.as_deref(), Some(" Title "));
    assert_eq!(
        read.header.lifecycle_target().coordinator_location,
        Some(("/repo".into(), None))
    );
    assert_eq!(read.through, 12.0);

    let statuses: Vec<_> = read.tasks.iter().map(|task| task.status).collect();
    use TaskStatus::*;
    assert_eq!(
        statuses,
        [Completed, Blocked, Dispatching, NeedsInput, Withdrawn]
    );
    let unnamed = &read.tasks[1];
    assert_eq!((unnamed.id.as_str(), unnamed.role()), ("node-1", "worker"));
    assert!(unnamed.key.starts_with("v3-") && unnamed.key.len() == 64);
    assert_eq!(unnamed.title, unnamed.key);
    assert_eq!(unnamed.blocked_by, ["api"]);
    assert_eq!(read.tasks[0].dependents(), 1);
    assert!(read.tasks[2].is_sub_mission() && read.tasks[2].outstanding_execution());
    assert_eq!(read.tasks[2].child_mission_id(), Some("msn_child"));

    // The current result stays with the two latest others.
    assert_eq!(read.tasks[0].report_count, 4);
    assert_eq!(read.tasks[0].report().unwrap().id, "r3");
    let kept: Vec<_> = read
        .reports
        .iter()
        .map(|report| report.id.as_str())
        .collect();
    assert_eq!(kept, ["r4", "r3", "r2"]);
}

#[test]
fn a_pause_withholds_the_form_or_lists_the_working_conversations() {
    let plan = json!([
        step("a", "running", json!({"sessionID": "ses_worker"})),
        step("b", "running", json!({"sessionID": "ses_coord"})),
        step(
            "c",
            "running",
            json!({"sessionID": "ses_child", "kind": "mission"})
        ),
        step("d", "completed", json!({"sessionID": "ses_done"})),
    ]);
    let paused = map(json!({"status": "paused", "gracefulPause": true, "plan": plan})).unwrap();
    let root = &paused.header.root;
    assert_eq!(root.graceful_pause, Some(true));
    assert_eq!(
        root.running_task_session_ids.as_deref().unwrap(),
        ["ses_worker"]
    );
    assert!(root.edit_configuration().is_some());

    let stopping =
        map(json!({"status": "paused", "gracefulPause": true, "stopPending": true})).unwrap();
    let root = &stopping.header.root;
    assert!(root.stop_pending && root.graceful_pause.is_none());
    assert!(root.running_task_session_ids.is_none() && root.edit_configuration().is_none());
}

#[test]
fn only_a_receipt_naming_its_request_settles_it() {
    let receipt = json!({"id": "req", "requestID": "req", "action": "pause", "expectedRevision": 6,
        "completedRevision": 7, "pending": 0, "receipts": 0, "unconfirmedReceipts": 0,
        "partialDescendants": 0});
    let read = map(json!({"control": receipt})).unwrap();
    assert_eq!(read.header.control.unwrap().completed_revision, Some(7));
    let mut unnamed = receipt.clone();
    unnamed["requestID"] = Value::Null;
    assert!(
        map(json!({"control": unnamed}))
            .unwrap()
            .header
            .control
            .is_none()
    );
    let mut future = receipt;
    future["completedRevision"] = json!(8);
    assert!(map(json!({"control": future})).is_err());
}

#[test]
fn a_foreign_or_ambiguous_map_is_refused() {
    for (project, mission) in [("other", "msn_one"), ("project", "msn_two")] {
        let answer = serde_json::from_value(answer(json!({}))).unwrap();
        assert!(decode(answer, project, mission).is_err());
    }
    let twice = json!([step("a", "ready", json!({})), step("a", "ready", json!({}))]);
    assert!(map(json!({"plan": twice})).is_err());
}

#[test]
fn bridge_one_time_edit_must_not_accept_an_objective_the_engine_will_truncate() {
    use crate::missions::{MISSION_OBJECTIVE_MAX, UpdateMissionRequest, utf16_len};

    let objective = "a".repeat(MISSION_OBJECTIVE_MAX - 2) + "🦀";
    let mut request = UpdateMissionRequest::new(4, objective, None).unwrap();
    assert_eq!(utf16_len(&request.objective), MISSION_OBJECTIVE_MAX);
    request.validate().unwrap();
    request.objective.push('x');
    assert!(
        request.validate().is_err(),
        "accepted {} UTF-16 units for a {}-unit field",
        utf16_len(&request.objective),
        MISSION_OBJECTIVE_MAX
    );
}

#[test]
fn bridge_v3_report_keeps_the_structured_deliverable() {
    let wire = json!({
        "id":"rpt_1", "nodeKey":"judge", "sessionID":"ses_worker", "outcome":"completed",
        "createdAt":12, "summary":"Comparison", "evidence":[], "next":[],
        "artifact":{"version":1,"kind":"comparison","runRefs":["left","right"],"verdict":"a",
            "results":[{"criterion":"quality","a":8,"b":7,"observation":"Fewer errors",
                "evidence":[{"kind":"file","path":"scores.txt","sha256":"a".repeat(64)}]}]}
    });
    assert!(crate::missions::CompareArtifact::parse(&wire["artifact"]).is_some());
    let doc: crate::missions::v3::MissionDocV3 = serde_json::from_value(json!({
        "version":3, "id":"msn_1", "projectID":"project", "projectCanonical":"/repo",
        "parentID":null, "rootID":"msn_1", "title":"Compare", "objective":"Judge both runs",
        "template":"compare", "status":"idle", "autoReport":true,
        "launches":1, "launchLimit":2, "launchEndsAt":5000,
        "nodes":[], "schedules":[], "runs":[], "reports":[wire],
        "revision":4, "createdAt":1, "updatedAt":12
    }))
    .unwrap();
    let decoded = serde_json::to_value(&doc.reports[0]).unwrap();
    assert_eq!(decoded["summary"], wire["summary"]);
    assert_eq!(decoded["artifact"], wire["artifact"]);
}

#[test]
fn a_created_mission_carries_its_lifecycle_target() {
    use crate::missions::one_time::{CreateMissionOutcome, settle_create};

    let CreateMissionOutcome::Created(created) = settle_create(
        reqwest::StatusCode::OK,
        &json!({
            "mission": {
                "id": "msn_root", "revision": 4, "projectID": "proj_1", "projectCanonical": "/repo",
                "coordinatorSessionId": "ses_root",
                "actors": [{"kind": "coordinator", "sessionId": "ses_root",
                    "location": {"directory": "/repo"}}]
            },
            "missionID": "msn_root",
            "coordinatorSessionId": "ses_root",
            "acknowledgement": "fresh",
        }),
    ) else {
        panic!("expected Created");
    };
    let target = created.lifecycle_target.expect("lifecycle target");
    assert_eq!(
        (target.mission.as_str(), target.coordinator.as_str()),
        ("msn_root", "ses_root")
    );
    assert_eq!(target.coordinator_location, Some(("/repo".into(), None)));
}
