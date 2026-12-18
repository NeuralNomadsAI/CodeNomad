use super::*;
use crate::{
    backend::Backend,
    missions::{RevisionChanged, TaskMode, Template},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const ORDER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[test]
fn bridge_one_time_edit_must_not_accept_an_objective_the_engine_will_truncate() {
    use crate::missions::{MISSION_OBJECTIVE_MAX, UpdateMissionRequest};

    let objective = "a".repeat(MISSION_OBJECTIVE_MAX - 2) + "🦀";
    let mut request = UpdateMissionRequest::new(4, objective, None).unwrap();
    assert_eq!(units(&request.objective), MISSION_OBJECTIVE_MAX);
    request.validate().unwrap();
    request.objective.push('x');
    assert!(
        request.validate().is_err(),
        "accepted {} UTF-16 units for a {}-unit field",
        units(&request.objective),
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

fn source(text: String, source: &str, revision: u64) -> [Value; 2] {
    let digest = URL_SAFE_NO_PAD.encode(Sha256::digest(
        format!("[{text}]")
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    ));
    let characters = units(&text);
    let split = text.find('🦀').map_or(1, |start| start + '🦀'.len_utf8());
    let offset = units(&text[..split]);
    let mut first = json!({
        "available":true,"version":1,"projectID":"project","source":source,"missionID":"mission","revision":revision,
        "discardedEvents":0,"controlUnavailable":false,"notificationUnavailable":false,"cleanupUnavailable":false,
        "page":{"digest":digest,"total":1,"pieces":[{"index":0,"offset":0,"characters":characters,"text":&text[..split]}]}
    });
    if source == "mission" {
        first["header"] = json!(true);
    }
    let mut last = first.clone();
    last["page"]["pieces"][0]["offset"] = json!(offset);
    last["page"]["pieces"][0]["text"] = json!(&text[split..]);
    first["page"]["next"] = json!({"digest":digest,"index":0,"offset":offset});
    [first, last]
}

fn backend() -> Backend {
    let mut backend = Backend::unauthenticated("http://127.0.0.1:1").unwrap();
    backend.workspace = "workspace".into();
    backend
}

fn header_row() -> Value {
    let descriptor = json!({"characters":2,"digest":ORDER,"total":0,"array":true});
    json!({
        "root":{"version":1,"id":"mission","projectID":"project","projectCanonical":"/fixture",
            "title":"Fiche 🦀","excerpt":"Objective","template":"custom","status":"active",
            "coordinatorSessionId":"ses_fixture","revision":3,"createdAt":1,"updatedAt":3,
            "historyTruncated":false,"bodies":{}},
        "collections":{"actors":descriptor,"history":descriptor,"reports":descriptor},
        "tasks":{"page":{"order":ORDER,"offset":0,"end":1,"total":1,"reports":0,"counts":{"ready":1}},
            "pins":[],"reportPins":[],"version":ORDER}
    })
}

fn verified<T>(mut read: DetailRead<T>, [first, last]: [Value; 2]) -> Result<T> {
    assert!(read.read.accept(first)?.is_none());
    (read.decode)(read.read.accept(last)?.expect("final slice"))
}

#[test]
fn detail_is_project_mission_and_revision_fenced_before_task_publication() {
    let b = backend();
    let open = || b.mission_header("project", "mission").unwrap();
    let original = source(header_row().to_string(), "mission", 3);
    let header = verified(open(), original.clone()).unwrap();
    assert_eq!(header.root.title.as_deref(), Some("Fiche 🦀"));
    for (key, invalid) in [
        ("projectID", json!("other")),
        ("missionID", json!("other")),
        ("revision", json!(4)),
    ] {
        let mut changed = original.clone();
        changed[1][key] = invalid;
        assert!(verified(open(), changed).is_err(), "{key}");
    }
    let mut changed = original;
    let text = changed[1]["page"]["pieces"][0]["text"].as_str().unwrap();
    changed[1]["page"]["pieces"][0]["text"] =
        json!(format!("{} ", text.strip_suffix('}').unwrap()));
    assert!(verified(open(), changed).is_err());

    let task = json!({"id":"tsk-one","key":"task-one","title":"Task 🦀","role":"specialist","status":"ready",
        "blockedBy":[],"order":0,"createdAt":1,"updatedAt":1,"dependents":0,"reportCount":0,"outstandingExecution":false});
    let window = json!({"taskPage":header_row()["tasks"]["page"],"tasks":[task],"reports":[]});
    let open = || b.mission_task_window("project", &header, 0).unwrap();
    let good = verified(open(), source(window.to_string(), "tasks", 3)).unwrap();
    assert_eq!(good.tasks[0].title, "Task 🦀");
    let skew = verified(open(), source(window.to_string(), "tasks", 4)).unwrap_err();
    assert_eq!(
        skew.downcast_ref::<RevisionChanged>().map(|error| error.0),
        Some(4)
    );
    let mut foreign = window;
    foreign["tasks"][0]["order"] = json!(1);
    assert!(verified(open(), source(foreign.to_string(), "tasks", 3)).is_err());
}

#[test]
fn pending_stop_requires_an_active_paused_header() {
    let b = backend();
    let decode = |row: &Value| {
        verified(
            b.mission_header("project", "mission").unwrap(),
            source(row.to_string(), "mission", 3),
        )
    };
    let mut row = header_row();
    assert!(!decode(&row).unwrap().root.stop_pending);
    row["root"]["stopPending"] = json!(true);
    assert!(decode(&row).is_err());
    row["root"]["runState"] = json!("paused");
    assert!(decode(&row).unwrap().root.stop_pending);
    row["root"]["gracefulPause"] = json!(true);
    assert!(decode(&row).is_err());
}

#[test]
fn graceful_pause_accepts_only_bounded_distinct_worker_sessions() {
    let b = backend();
    let mut row = header_row();
    row["root"]["runState"] = json!("paused");
    row["root"]["gracefulPause"] = json!(true);
    row["tasks"]["page"]["counts"] = json!({"dispatching":1});
    let mut decode = |ids: Value| {
        row["root"]["runningTaskSessionIDs"] = ids;
        verified(
            b.mission_header("project", "mission").unwrap(),
            source(row.to_string(), "mission", 3),
        )
    };
    let header = decode(json!(["ses_worker"])).unwrap();
    assert_eq!(header.root.graceful_pause, Some(true));
    assert_eq!(
        header.root.running_task_session_ids.unwrap(),
        ["ses_worker"]
    );
    for invalid in [
        json!(["global"]),
        json!(["ses_fixture"]),
        json!(["ses_worker", "ses_worker"]),
        json!(["invalid session"]),
        json!((0..129).map(|i| format!("ses_{i}")).collect::<Vec<_>>()),
    ] {
        assert!(decode(invalid).is_err());
    }
}

#[test]
fn header_decodes_optional_task_mode_and_tolerates_legacy_coordinator_goal() {
    let b = backend();
    let open = || b.mission_header("project", "mission").unwrap();

    // Omitted fields remain backward compatible.
    let base = header_row();
    let decoded = verified(open(), source(base.to_string(), "mission", 3)).unwrap();
    assert_eq!(decoded.root.template(), Template::Custom);
    assert_eq!(decoded.root.task_mode(), None);

    // Legacy coordinatorGoal: true/false and taskMode: independent decode without error.
    let mut enabled = base.clone();
    enabled["root"]["coordinatorGoal"] = json!(true);
    enabled["root"]["taskMode"] = json!("independent");
    enabled["root"]["template"] = json!("compare");
    let decoded = verified(open(), source(enabled.to_string(), "mission", 3)).unwrap();
    assert_eq!(decoded.root.template(), Template::Compare);
    assert_eq!(decoded.root.task_mode(), Some(TaskMode::Independent));

    let mut disabled = base.clone();
    disabled["root"]["coordinatorGoal"] = json!(false);
    assert!(verified(open(), source(disabled.to_string(), "mission", 3)).is_ok());

    let mut bad_mode = base;
    bad_mode["root"]["taskMode"] = json!("daily");
    assert!(verified(open(), source(bad_mode.to_string(), "mission", 3)).is_err());
}

#[test]
fn task_detects_sub_mission_kind_and_child_mission_id() {
    let make = |extra: Value| -> Task {
        let mut obj = json!({
            "id": "tsk-1", "key": "sub", "title": "Sub", "role": "worker", "status": "ready",
            "blockedBy": [], "order": 0, "createdAt": 1, "updatedAt": 1,
            "dependents": 0, "reportCount": 0, "outstandingExecution": false,
        });
        for (k, v) in extra.as_object().unwrap() {
            obj[k] = v.clone();
        }
        serde_json::from_value(obj).unwrap()
    };

    let leaf = make(json!({}));
    assert!(!leaf.is_sub_mission());
    assert_eq!(leaf.child_mission_id(), None);

    let sub = make(json!({"kind": "mission", "childMissionID": "msn_child_1"}));
    assert!(sub.is_sub_mission());
    assert_eq!(sub.child_mission_id(), Some("msn_child_1"));

    let kind_only = make(json!({"kind": "mission"}));
    assert!(kind_only.is_sub_mission());
    assert_eq!(kind_only.child_mission_id(), None);

    let child_only = make(json!({"childMissionID": "msn_child_2"}));
    assert!(child_only.is_sub_mission());
    assert_eq!(child_only.child_mission_id(), Some("msn_child_2"));

    let empty_child = make(json!({"childMissionID": ""}));
    assert!(!empty_child.is_sub_mission());
    assert_eq!(empty_child.child_mission_id(), None);
}

#[test]
fn v2_compat_wire_shapes_decode_through_client_parsers() {
    use crate::missions::{
        DirectoryRows,
        codec::digest,
        one_time::{CreateMissionOutcome, settle_create},
    };
    use reqwest::StatusCode;

    let b = backend();

    // 1. `summaries` panel-page with parent + draft sub-mission (strict deny_unknown_fields).
    let root_row = json!({
        "id": "msn_root",
        "rootID": "msn_root",
        "title": "Root Mission",
        "objective": "Ship recursive missions",
        "status": "active",
        "runState": "running",
        "coordinatorSessionId": "ses_root",
        "actorCount": 3,
        "updatedAt": 2000.0,
        "revision": 4,
        "finishSequence": Value::Null,
        "taskCount": 2,
    })
    .to_string();
    let child_row = json!({
        "id": "msn_child",
        "parentID": "msn_root",
        "rootID": "msn_root",
        "title": "Child UI Mission",
        "objective": "Build tree navigation",
        "status": "active",
        "runState": "prepared",
        "coordinatorSessionId": "pending:msn_child",
        "actorCount": 0,
        "updatedAt": 1900.0,
        "revision": 1,
        "finishSequence": Value::Null,
        "taskCount": 0,
    })
    .to_string();
    let rows = vec![root_row, child_row];
    let order = digest(&rows);
    let pieces: Vec<Value> = rows
        .iter()
        .enumerate()
        .map(|(index, text)| {
            json!({
                "index": index,
                "offset": 0,
                "characters": text.encode_utf16().count(),
                "text": text,
            })
        })
        .collect();
    let mut dir_read = b.mission_summaries(Some("proj_1"), 0, None, true).unwrap();
    let page = dir_read
        .accept(json!({
            "available": true,
            "version": 1,
            "projectID": "proj_1",
            "source": "summaries",
            "finishHighWater": 0,
            "discardedEvents": 0,
            "controlUnavailable": false,
            "notificationUnavailable": false,
            "cleanupUnavailable": false,
            "window": { "offset": 0, "end": 2, "total": 2, "order": order },
            "missionID": Value::Null,
            "revision": Value::Null,
            "header": Value::Null,
            "field": Value::Null,
            "part": Value::Null,
            "phase": Value::Null,
            "observedAt": Value::Null,
            "taskMarksThrough": Value::Null,
            "page": { "digest": order, "total": 2, "pieces": pieces, "next": Value::Null },
        }))
        .unwrap()
        .unwrap();
    let DirectoryRows::Summaries(summaries) = page.rows else {
        panic!("expected summaries");
    };
    assert_eq!(summaries.len(), 2);
    assert_eq!(summaries[1].parent_id.as_deref(), Some("msn_root"));
    assert_eq!(summaries[1].root_id.as_deref(), Some("msn_root"));
    assert_eq!(summaries[1].coordinator_session_id, "pending:msn_child");

    // 2. `mission` header + `tasks` window with actorSessionId and childMissionID.
    let task_report = json!({
        "id": "rep-node_task_1",
        "taskKey": "api",
        "sessionId": "ses_worker_1",
        "outcome": "completed",
        "createdAt": 1500,
        "excerpt": "Implemented routes",
    });
    let task_0 = json!({
        "id": "node_task_1",
        "key": "api",
        "kind": "task",
        "title": "Implement API",
        "status": "completed",
        "blockedBy": [],
        "order": 0,
        "reportCount": 1,
        "role": "developer",
        "createdAt": 1100,
        "updatedAt": 1500,
        "dependents": 1,
        "outstandingExecution": false,
        "lateReports": [],
        "bodies": {},
        "report": task_report,
        "actorSessionId": "ses_worker_1",
    });
    let task_1 = json!({
        "id": "node_sub_1",
        "key": "sub-ui",
        "kind": "mission",
        "title": "Child UI Mission",
        "status": "dispatching",
        "blockedBy": ["api"],
        "order": 1,
        "reportCount": 0,
        "role": "worker",
        "createdAt": 1200,
        "updatedAt": 1900,
        "dependents": 0,
        "outstandingExecution": true,
        "lateReports": [],
        "bodies": {},
        "childMissionID": "msn_child",
        "actorSessionId": "ses_child_coord",
    });
    let task_order = digest(&[task_0.to_string(), task_1.to_string()]);
    let empty_digest = digest(&[]);
    let reports_digest = digest(&[task_report.to_string()]);
    let header_json = json!({
        "root": {
            "id": "msn_root",
            "title": "Root Mission",
            "excerpt": "Ship recursive missions",
            "status": "active",
            "runState": "running",
            "revision": 4,
            "projectID": "proj_1",
            "projectCanonical": "/repo",
            "coordinatorSessionId": "ses_root",
            "version": 1,
            "template": "delivery",
            "taskMode": "native",
            "createdAt": 1000.0,
            "updatedAt": 2000.0,
            "historyTruncated": false,
            "bodies": {},
        },
        "tasks": {
            "page": {
                "order": task_order,
                "offset": 0,
                "end": 2,
                "total": 2,
                "counts": { "completed": 1, "dispatching": 1 },
                "reports": 1,
                "attention": Value::Null,
            },
            "pins": [],
            "reportPins": [],
            "version": task_order,
        },
        "collections": {
            "actors": { "characters": 2, "digest": empty_digest, "total": 3, "array": true, "order": Value::Null },
            "history": { "characters": 2, "digest": empty_digest, "total": 0, "array": true, "order": Value::Null },
            "reports": { "characters": 2, "digest": reports_digest, "total": 1, "array": true, "order": Value::Null },
        },
        "coordinator": { "kind": "coordinator", "sessionId": "ses_root", "location": { "directory": "/repo" } },
        "control": Value::Null,
    })
    .to_string();
    let header_digest = digest(std::slice::from_ref(&header_json));
    let mut hdr_read = b.mission_header("proj_1", "msn_root").unwrap();
    let header = hdr_read
        .accept(json!({
            "available": true,
            "version": 1,
            "projectID": "proj_1",
            "source": "mission",
            "finishHighWater": Value::Null,
            "discardedEvents": 0,
            "controlUnavailable": false,
            "notificationUnavailable": false,
            "cleanupUnavailable": false,
            "window": Value::Null,
            "missionID": "msn_root",
            "revision": 4,
            "header": true,
            "field": Value::Null,
            "part": Value::Null,
            "phase": Value::Null,
            "observedAt": Value::Null,
            "taskMarksThrough": Value::Null,
            "page": {
                "digest": header_digest,
                "total": 1,
                "pieces": [{ "index": 0, "offset": 0, "characters": header_json.encode_utf16().count(), "text": header_json }],
                "next": Value::Null,
            },
        }))
        .unwrap()
        .unwrap();

    let window_json = json!({
        "taskPage": {
            "order": task_order,
            "offset": 0,
            "end": 2,
            "total": 2,
            "counts": { "completed": 1, "dispatching": 1 },
            "reports": 1,
            "attention": Value::Null,
        },
        "tasks": [task_0, task_1],
        "reports": [task_report],
    })
    .to_string();
    let window_digest = digest(std::slice::from_ref(&window_json));
    let mut tasks_read = b.mission_task_window("proj_1", &header, 0).unwrap();
    let window = tasks_read
        .accept(json!({
            "available": true,
            "version": 1,
            "projectID": "proj_1",
            "source": "tasks",
            "finishHighWater": Value::Null,
            "discardedEvents": 0,
            "controlUnavailable": false,
            "notificationUnavailable": false,
            "cleanupUnavailable": false,
            "window": Value::Null,
            "missionID": "msn_root",
            "revision": 4,
            "header": Value::Null,
            "field": Value::Null,
            "part": Value::Null,
            "phase": Value::Null,
            "observedAt": Value::Null,
            "taskMarksThrough": Value::Null,
            "page": {
                "digest": window_digest,
                "total": 1,
                "pieces": [{ "index": 0, "offset": 0, "characters": window_json.encode_utf16().count(), "text": window_json }],
                "next": Value::Null,
            },
        }))
        .unwrap()
        .unwrap();
    assert_eq!(window.tasks.len(), 2);
    assert_eq!(window.tasks[0].actor_session_id(), Some("ses_worker_1"));
    assert!(window.tasks[1].is_sub_mission());
    assert_eq!(window.tasks[1].child_mission_id(), Some("msn_child"));
    assert_eq!(window.tasks[1].actor_session_id(), Some("ses_child_coord"));

    // 3. `POST /missions` response parses with lifecycle_target = Some(...).
    let CreateMissionOutcome::Created(created) = settle_create(
        StatusCode::OK,
        &json!({
            "mission": {
                "id": "msn_root",
                "revision": 4,
                "projectID": "proj_1",
                "projectCanonical": "/repo",
                "coordinatorSessionId": "ses_root",
                "actors": [{
                    "kind": "coordinator",
                    "sessionId": "ses_root",
                    "location": { "directory": "/repo" }
                }]
            },
            "missionID": "msn_root",
            "coordinatorSessionId": "ses_root",
            "acknowledgement": "fresh",
        }),
    ) else {
        panic!("expected Created");
    };
    let target = created
        .lifecycle_target
        .expect("lifecycle_target must be populated");
    assert_eq!(target.mission, "msn_root");
    assert_eq!(target.coordinator, "ses_root");
    assert_eq!(target.coordinator_location, Some(("/repo".into(), None)));
}
