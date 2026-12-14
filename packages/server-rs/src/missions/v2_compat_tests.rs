use super::*;
use std::collections::BTreeSet;

#[path = "bridge_tests.rs"]
mod bridge;
#[path = "completion_sequence_tests.rs"]
mod completion_sequence;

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

#[test]
fn project_summary_emits_only_strict_client_summary_fields_including_draft_fallback() {
    let allowed: BTreeSet<&str> = [
        "id",
        "parentID",
        "rootID",
        "title",
        "objective",
        "status",
        "runState",
        "coordinatorSessionId",
        "actorCount",
        "updatedAt",
        "revision",
        "finishSequence",
        "taskCount",
    ]
    .into_iter()
    .collect();

    let root = project_summary(&parent_doc());
    let root_obj = root.as_object().unwrap();
    for key in root_obj.keys() {
        assert!(allowed.contains(key.as_str()), "unexpected summary key: {key}");
    }
    assert!(!root_obj.contains_key("parentID"));
    assert_eq!(root_obj["rootID"], "msn_root");
    assert_eq!(root_obj["coordinatorSessionId"], "ses_root");
    assert_eq!(root_obj["actorCount"], 3);
    assert_eq!(root_obj["taskCount"], 2);
    assert_eq!(root_obj["status"], "active");
    assert_eq!(root_obj["runState"], "running");

    let child = project_summary(&child_draft_doc());
    let child_obj = child.as_object().unwrap();
    for key in child_obj.keys() {
        assert!(allowed.contains(key.as_str()), "unexpected child summary key: {key}");
    }
    assert_eq!(child_obj["parentID"], "msn_root");
    assert_eq!(child_obj["rootID"], "msn_root");
    assert_eq!(child_obj["status"], "active");
    assert_eq!(child_obj["runState"], "prepared");
    assert_eq!(child_obj["coordinatorSessionId"], "pending:msn_child");
    assert_eq!(child_obj["actorCount"], 0);
}

#[test]
fn compact_inventory_preserves_summary_counts_and_calendar_status_across_windows() {
    let mut doc = parent_doc();
    doc["status"] = json!("paused");
    doc["schedules"] = json!([{"id":"daily"}]);
    let expected = project_summary(&doc);
    doc["scheduled"] = json!(true);
    doc["schedules"] = json!([]);
    doc["taskCount"] = expected["taskCount"].clone();
    doc["actorCount"] = expected["actorCount"].clone();
    doc.as_object_mut().unwrap().remove("nodes");
    assert_eq!(project_summary(&doc), expected);
    let rows = [expected.to_string()];
    let order = "a".repeat(43);
    let req = json!({"window":{"offset":100,"order":order}});
    let page = list_window("summaries", "proj_1", &rows, 101, &order, &req);
    assert_eq!(page["window"], json!({"offset":100,"end":101,"total":101,"order":order}));
    assert_eq!(page["page"]["pieces"][0]["text"], rows[0]);
    assert_eq!(list_window("summaries", "proj_1", &rows, 101, "changed", &req)["available"], false);
}

#[test]
fn oversized_summary_page_resumes_by_cursor_under_the_client_body_limit() {
    // 50 summaries with long, escaped and non-ASCII objectives exceed 64 KiB in one body.
    let rows: Vec<String> = (0..50)
        .map(|i| {
            let mut doc = parent_doc();
            doc["id"] = json!(format!("msn_{i}"));
            doc["objective"] = json!(format!("{i} \"é😀\n\u{1}{}", "x".repeat(1_100)));
            project_summary(&doc).to_string()
        })
        .collect();
    let req = json!({ "source": "summaries", "initial": true });
    let (mut rebuilt, mut partial, mut cursor, mut responses) = (Vec::<String>::new(), String::new(), None, 0);
    loop {
        let mut envelope = build_list_page_envelope("summaries", "proj_1", &rows, &req);
        paginate(&mut envelope, cursor.as_ref());
        assert!(serde_json::to_vec(&envelope).unwrap().len() < 64 * 1024);
        assert_eq!(envelope["page"]["digest"], rows_digest(&rows));
        for piece in envelope["page"]["pieces"].as_array().unwrap() {
            assert_eq!(piece["index"].as_u64().unwrap() as usize, rebuilt.len());
            assert_eq!(piece["offset"].as_u64().unwrap() as usize, partial.encode_utf16().count());
            partial.push_str(piece["text"].as_str().unwrap());
            if partial.encode_utf16().count() == piece["characters"].as_u64().unwrap() as usize {
                rebuilt.push(std::mem::take(&mut partial));
            }
        }
        responses += 1;
        match &envelope["page"]["next"] {
            Value::Null => break,
            next => cursor = Some(next.clone()),
        }
    }
    assert!(responses > 1);
    assert_eq!(rebuilt, rows);

    let mut stale = build_list_page_envelope("summaries", "proj_1", &rows, &req);
    paginate(&mut stale, Some(&json!({ "digest": rows_digest(&rows[1..]), "index": 1, "offset": 0 })));
    assert_eq!(stale, json!({ "available": false, "reason": "changed" }));
}

#[test]
fn panel_page_envelopes_match_codenomad_client_contracts() {
    let docs = [parent_doc(), child_draft_doc()];
    let rows: Vec<String> = docs.iter().map(|d| project_summary(d).to_string()).collect();

    let initial =
        build_list_page_envelope("summaries", "proj_1", &rows, &json!({ "source": "summaries", "initial": true }));
    assert_eq!(initial["finishHighWater"], 0);
    assert_eq!(initial["window"]["total"], 2);
    assert_eq!(initial["page"]["digest"], rows_digest(&rows));
    assert!(initial["missionID"].is_null());
    assert!(initial["revision"].is_null());

    let refresh = build_list_page_envelope("summaries", "proj_1", &rows, &json!({ "source": "summaries" }));
    assert!(refresh["finishHighWater"].is_null());

    let header_env = build_mission_header_envelope("proj_1", "/repo", "/repo", "msn_root", &docs[0], None);
    assert_eq!(header_env["source"], "mission");
    assert_eq!(header_env["missionID"], "msn_root");
    assert_eq!(header_env["revision"], 4);
    assert_eq!(header_env["header"], true);
    assert!(header_env["window"].is_null());
    assert_eq!(header_env["page"]["total"], 1);
    let header_text = header_env["page"]["pieces"][0]["text"].as_str().unwrap();
    assert_eq!(header_env["page"]["digest"], rows_digest(&[header_text.to_owned()]));
    let header: Value = serde_json::from_str(header_text).unwrap();
    assert_eq!(header["root"]["version"], 1);
    assert_eq!(header["root"]["coordinatorSessionId"], "ses_root");
    assert_eq!(header["tasks"]["page"]["total"], 2);
    assert_eq!(header["tasks"]["page"]["reports"], 1);
    assert_eq!(header["collections"]["reports"]["total"], 1);
    assert!(header["root"].get("objective").is_none());
    let order = header["tasks"]["page"]["order"].as_str().unwrap();

    let tasks_env = build_tasks_envelope(
        "proj_1",
        "msn_root",
        &docs[0],
        &json!({ "missionID": "msn_root", "order": order, "offset": 0 }),
    );
    assert_eq!(tasks_env["source"], "tasks");
    assert_eq!(tasks_env["missionID"], "msn_root");
    assert!(tasks_env["window"].is_null());
    assert!(tasks_env["header"].is_null());
    let tasks_text = tasks_env["page"]["pieces"][0]["text"].as_str().unwrap();
    let task_window: Value = serde_json::from_str(tasks_text).unwrap();
    assert_eq!(task_window["taskPage"]["order"], order);
    assert_eq!(task_window["taskPage"]["offset"], 0);
    assert_eq!(task_window["taskPage"]["end"], 2);
    assert_eq!(task_window["tasks"][0]["actorSessionId"], "ses_worker_1");
    assert!(task_window["tasks"][0].get("actorSessionID").is_none());
    assert_eq!(task_window["tasks"][0]["dependents"], 1);
    assert_eq!(task_window["tasks"][1]["kind"], "mission");
    assert_eq!(task_window["tasks"][1]["childMissionID"], "msn_child");
    assert_eq!(task_window["tasks"][1]["actorSessionId"], "ses_child_coord");
    assert_eq!(task_window["reports"].as_array().unwrap().len(), 1);
    assert_eq!(task_window["reports"][0]["taskKey"], "api");

    let lookup_env = build_tasks_envelope(
        "proj_1",
        "msn_root",
        &docs[0],
        &json!({ "missionID": "msn_root", "order": order, "ids": ["node_sub_1"] }),
    );
    let lookup_window: Value = serde_json::from_str(lookup_env["page"]["pieces"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(lookup_window["taskPage"]["offset"], 0);
    assert_eq!(lookup_window["taskPage"]["end"], 0);
    assert_eq!(lookup_window["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(lookup_window["tasks"][0]["id"], "node_sub_1");
}

#[test]
fn create_response_includes_lifecycle_target_fields() {
    let created = build_create_response(&parent_doc(), "proj_1", "/repo", "/repo");
    assert_eq!(created["coordinatorSessionId"], "ses_root");
    assert_eq!(created["acknowledgement"], "fresh");
    assert_eq!(created["mission"]["id"], "msn_root");
    assert_eq!(created["mission"]["projectID"], "proj_1");
    assert_eq!(created["mission"]["projectCanonical"], "/repo");
    assert_eq!(created["mission"]["coordinatorSessionId"], "ses_root");
    assert_eq!(created["mission"]["actors"][0]["kind"], "coordinator");
    assert_eq!(created["mission"]["actors"][0]["sessionId"], "ses_root");
    assert_eq!(created["mission"]["actors"][0]["location"]["directory"], "/repo");
}

fn profiles_json() -> Value {
    json!({
        "coordinator": { "model": { "providerID": "anthropic", "id": "claude-opus-5-5", "variant": "high" } },
        "roles": { "worker": { "agent": "general", "model": { "providerID": "openai", "id": "gpt-6.2-sol" } } }
    })
}

#[test]
fn calendar_create_and_view_preserve_parent_id_and_match_client_schema() {
    let create_req = json!({
        "configuration": {
            "title": "Sub Sync",
            "objective": "Run nightly sub-mission",
            "template": "custom",
            "taskMode": "native",
            "parentID": "msn_root",
            "profiles": profiles_json(),
            "launch": {
                "when": [{ "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" }]
            }
        },
        "paused": true
    });
    let rpc_input = build_calendar_create_input(&create_req, Some("cal_client_9")).unwrap();
    assert_eq!(rpc_input["profiles"], profiles_json());
    let save_input = build_calendar_save_input(
        "msn_child",
        "cal_client_9",
        &json!({ "configuration": { "profiles": profiles_json() } }),
        None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(save_input["profiles"], profiles_json());
    assert_eq!(rpc_input["parentID"], "msn_root");
    assert_eq!(rpc_input["start"], false);
    assert_eq!(rpc_input["schedules"][0]["id"], "cal:cal_client_9");
    assert_eq!(rpc_input["schedules"][0]["kind"], "mission");
    assert_eq!(rpc_input["schedules"][0]["trigger"]["cron"], "0 9 * * *");

    let mut tagged_doc = child_draft_doc();
    tagged_doc["schedules"][0]["id"] = json!("cal:cal_client_9");
    tagged_doc["schedules"][0]["kind"] = json!("mission");
    tagged_doc["profiles"] = profiles_json();
    let view = project_calendar_view(&tagged_doc, &HashMap::new()).unwrap();
    assert_eq!(view["mission"]["profiles"], profiles_json());
    assert_eq!(project_map_header(&tagged_doc, "proj_1", "/repo", "/repo")["root"]["profiles"], profiles_json());
    assert_eq!(view["id"], "cal_client_9");
    assert_eq!(view["paused"], false);
    assert_eq!(view["missionID"], "msn_child");
    assert_eq!(view["mission"]["parentID"], "msn_root");
    assert_eq!(view["rules"][0]["automationID"], "aut_child_0");
    assert_eq!(view["rules"][0]["tz"], "UTC");
    assert_eq!(view["launch"], json!({ "when": [{ "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" }] }));
    assert!(view.get("available").is_none());
    assert!(view.get("state").is_none());

    let unsupported_event_req = json!({
        "configuration": {
            "title": "Unsupported Event",
            "objective": "Watch mission completion",
            "launch": {
                "when": [{ "kind": "mission-completed", "missionID": "msn_other" }]
            }
        }
    });
    let err = build_calendar_create_input(&unsupported_event_req, Some("cal_event")).unwrap_err();
    assert_eq!(err.0, Status::UNPROCESSABLE_ENTITY);
    assert_eq!(err.1.0["code"], "calendar-unsupported");
    assert_eq!(err.1.0["reason"], "event");
}

#[test]
fn calendar_create_maps_event_conditions_with_polling_and_cron_triggers() {
    let event_only_req = json!({
        "configuration": {
            "title": "Watch PRs",
            "objective": "Review incoming pull requests",
            "launch": {
                "when": [
                    { "kind": "github-pull-request", "repository": "org/repo", "author": "octocat" },
                    {
                        "kind": "repository-activity",
                        "provider": "github",
                        "host": "github.com",
                        "repository": "org/repo",
                        "event": "pull-request-created",
                        "author": "dependabot[bot]"
                    }
                ]
            }
        }
    });
    let input = build_calendar_create_input(&event_only_req, Some("cal_evt_1")).unwrap();
    let schedules = input["schedules"].as_array().unwrap();
    assert_eq!(schedules.len(), 1);
    assert_eq!(schedules[0]["id"], "cal:cal_evt_1");
    assert_eq!(schedules[0]["trigger"], json!({ "type": "every", "every": "15 minutes" }));
    assert_eq!(
        schedules[0]["conditions"],
        json!([
            { "kind": "github-pull-request", "repository": "org/repo", "author": "octocat" },
            {
                "kind": "repository-activity",
                "provider": "github",
                "host": "github.com",
                "repository": "org/repo",
                "event": "pull-request-opened",
                "author": "dependabot[bot]"
            }
        ])
    );

    let cron_with_condition_req = json!({
        "configuration": {
            "title": "Morning check",
            "objective": "Run when files changed",
            "launch": {
                "when": [
                    { "kind": "cron", "expression": "0 9 * * *", "zone": "Europe/Paris" },
                    { "kind": "files-changed", "paths": ["Cargo.toml"] }
                ]
            }
        }
    });
    let gated = build_calendar_create_input(&cron_with_condition_req, Some("cal_evt_2")).unwrap();
    let gated_schedules = gated["schedules"].as_array().unwrap();
    assert_eq!(gated_schedules.len(), 1);
    assert_eq!(
        gated_schedules[0]["trigger"],
        json!({ "type": "cron", "cron": "0 9 * * *", "tz": "Europe/Paris" })
    );
    assert_eq!(
        gated_schedules[0]["conditions"],
        json!([{ "kind": "files-changed", "paths": ["Cargo.toml"] }])
    );

    let mut roundtrip_doc = child_draft_doc();
    roundtrip_doc["schedules"] = Value::Array(schedules.clone());
    let view = project_calendar_view(&roundtrip_doc, &HashMap::new()).unwrap();
    assert_eq!(view["launch"]["when"], event_only_req["configuration"]["launch"]["when"]);
}

#[test]
fn calendars_save_omits_missing_and_null_fields() {
    let payload = json!({
        "title": "Morning Sync",
        "notes": Value::Null,
        "parentID": "msn_ignored",
    });
    let input = build_calendar_save_input("msn_cal_1", "cal_client_1", &payload, None).unwrap().unwrap();
    let obj = input.as_object().unwrap();
    assert_eq!(obj.get("missionID"), Some(&json!("msn_cal_1")));
    assert_eq!(obj.get("title"), Some(&json!("Morning Sync")));
    assert!(!obj.contains_key("objective"));
    assert!(!obj.contains_key("notes"));
    assert!(!obj.contains_key("parentID"));
    assert!(!obj.contains_key("schedules"));
}

#[test]
fn calendars_save_rejects_all_null_or_empty_payload() {
    let err = build_calendar_save_input("msn_cal_1", "cal_client_1", &json!({ "title": Value::Null }), None).unwrap_err();
    assert_eq!(err.0, Status::BAD_REQUEST);
    let parent_only =
        build_calendar_save_input("msn_cal_1", "cal_client_1", &json!({ "parentID": "msn_root" }), None).unwrap_err();
    assert_eq!(parent_only.0, Status::BAD_REQUEST);
}

#[test]
fn calendars_save_preserves_event_poll_schedule_on_title_only_edit() {
    let mut stored_doc = child_draft_doc();
    stored_doc["projectCanonical"] = json!("/repo");
    stored_doc["schedules"] = json!([{
        "id": "cal:cal_poll_15m",
        "name": "PR watch",
        "kind": "mission",
        "enabled": true,
        "automationID": "aut_15m",
        "trigger": { "type": "every", "every": "15 minutes" },
        "conditions": [
            {
                "kind": "repository-activity",
                "provider": "github",
                "host": "github.com",
                "repository": "org/repo",
                "event": "pull-request-opened",
                "author": "dependabot[bot]"
            },
            { "kind": "branch-commits", "ref": "refs/heads/main" }
        ],
        "checkpoints": [{ "key": "k1", "value": "v1" }]
    }]);
    let view = project_calendar_view(&stored_doc, &HashMap::new()).unwrap();
    let projected_when = view["launch"]["when"].clone();

    // Title-only edit echoing the projected launch.when omits schedules so stored ids,
    // automationID, and checkpoints stay untouched.
    let title_only = json!({
        "configuration": {
            "title": "Renamed PR watch",
            "launch": { "when": projected_when }
        }
    });
    let update = build_calendar_save_input("msn_child", "cal_poll_15m", &title_only, Some(&stored_doc))
        .unwrap()
        .unwrap();
    let obj = update.as_object().unwrap();
    assert_eq!(obj.get("missionID"), Some(&json!("msn_child")));
    assert_eq!(obj.get("title"), Some(&json!("Renamed PR watch")));
    assert!(!obj.contains_key("schedules"));

    // Criteria-only save with unchanged criteria is a no-op rather than a 400 error.
    let unchanged_only = json!({ "configuration": { "launch": { "when": view["launch"]["when"] } } });
    assert_eq!(
        build_calendar_save_input("msn_child", "cal_poll_15m", &unchanged_only, Some(&stored_doc)).unwrap(),
        None
    );

    // Changing the criteria rebuilds and sends schedules in the update.
    let modified = json!({
        "configuration": {
            "title": "Renamed PR watch",
            "launch": {
                "when": [{ "kind": "github-issue", "repository": "org/repo" }]
            }
        }
    });
    let replaced = build_calendar_save_input("msn_child", "cal_poll_15m", &modified, Some(&stored_doc))
        .unwrap()
        .unwrap();
    let schedules = replaced["schedules"].as_array().unwrap();
    assert_eq!(schedules.len(), 1);
    assert_eq!(schedules[0]["trigger"], json!({ "type": "every", "every": "15 minutes" }));
    assert_eq!(schedules[0]["conditions"], json!([{ "kind": "github-issue", "repository": "org/repo" }]));
}

#[test]
fn calendar_view_retains_disabled_cron_and_non_default_event_poll() {
    // A Mission with a disabled cron (even alongside an enabled cron) omits `launch` so the
    // editor retains the stored policy rather than silently re-enabling the disabled rule.
    let mut disabled_cron_doc = child_draft_doc();
    disabled_cron_doc["schedules"] = json!([
        {
            "id": "cal:cal_disabled_set",
            "name": "Morning",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_m",
            "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" }
        },
        {
            "id": "sch_disabled_eve",
            "name": "Evening",
            "kind": "mission",
            "enabled": false,
            "automationID": "aut_e",
            "trigger": { "type": "cron", "cron": "0 18 * * *", "tz": "UTC" }
        }
    ]);
    let disabled_view = project_calendar_view(&disabled_cron_doc, &HashMap::new()).unwrap();
    assert!(
        disabled_view.get("launch").is_none(),
        "disabled cron schedule must stay retained rather than editable"
    );
    assert_eq!(disabled_view["rules"].as_array().unwrap().len(), 2);

    // A two-hour event poll also omits `launch` so changing a repository cannot silently
    // downgrade the cadence to 15 minutes; title-only edits omit `launch` and keep the 2h poll.
    let mut poll_2h_doc = child_draft_doc();
    poll_2h_doc["schedules"] = json!([{
        "id": "cal:cal_poll_2h",
        "name": "Every 2h PR watch",
        "kind": "mission",
        "enabled": true,
        "automationID": "aut_2h",
        "trigger": { "type": "every", "every": "2 hours" },
        "conditions": [{ "kind": "github-pull-request", "repository": "org/repo" }]
    }]);
    let poll_2h_view = project_calendar_view(&poll_2h_doc, &HashMap::new()).unwrap();
    assert!(
        poll_2h_view.get("launch").is_none(),
        "non-15-minute event poll must stay retained rather than editable"
    );
    let title_only = json!({ "configuration": { "title": "Renamed 2h watch" } });
    let update = build_calendar_save_input("msn_child", "cal_poll_2h", &title_only, Some(&poll_2h_doc))
        .unwrap()
        .unwrap();
    assert_eq!(update["title"], "Renamed 2h watch");
    assert!(update.get("schedules").is_none());
}

#[test]
fn one_time_launch_maps_to_an_at_trigger_and_projects_back() {
    let once = json!({ "kind": "at", "at": "2026-12-24T09:30", "zone": "Europe/Paris" });
    let input = build_calendar_create_input(
        &json!({ "configuration": { "title": "Once", "objective": "Run once", "launch": { "when": [once.clone()] } } }),
        Some("cal_once"),
    )
    .unwrap();
    assert_eq!(input["schedules"][0]["trigger"], json!({ "type": "at", "at": "2026-12-24T09:30", "tz": "Europe/Paris" }));
    assert!(input["schedules"][0].get("conditions").is_none());

    let mut doc = child_draft_doc();
    doc["schedules"] = input["schedules"].clone();
    let view = project_calendar_view(&doc, &HashMap::new()).unwrap();
    assert_eq!(view["launch"]["when"], json!([once]));

    // A one-time launch carries no event condition.
    let mixed = json!({ "configuration": { "title": "Mixed", "objective": "Mixed", "launch": { "when": [
        once, { "kind": "files-changed", "paths": ["Cargo.toml"] }
    ] } } });
    assert!(build_calendar_create_input(&mixed, Some("cal_mixed_once")).is_err());
}

#[test]
fn calendar_view_round_trip_retains_lossy_schedules_and_projects_exact_ones() {
    // 1. `repository-activity` with `activity: "issues"` would rewrite into `event` on save -> retained.
    let mut activity_doc = child_draft_doc();
    activity_doc["schedules"] = json!([{
        "id": "cal:cal_act_issues",
        "name": "Issues activity",
        "kind": "mission",
        "enabled": true,
        "automationID": "aut_act",
        "trigger": { "type": "every", "every": "15 minutes" },
        "conditions": [{
            "kind": "repository-activity",
            "provider": "github",
            "host": "github.com",
            "repository": "org/repo",
            "activity": "issues"
        }]
    }]);
    let activity_view = project_calendar_view(&activity_doc, &HashMap::new()).unwrap();
    assert!(
        activity_view.get("launch").is_none(),
        "activity: issues schedule must stay retained rather than rewriting to event form"
    );

    // 2. Two enabled schedules sharing the same cron would collapse into one row -> retained.
    let mut dup_cron_doc = child_draft_doc();
    dup_cron_doc["schedules"] = json!([
        {
            "id": "cal:cal_dup_cron",
            "name": "Morning A",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_a",
            "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" }
        },
        {
            "id": "sch_dup_b",
            "name": "Morning B",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_b",
            "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" }
        }
    ]);
    let dup_cron_view = project_calendar_view(&dup_cron_doc, &HashMap::new()).unwrap();
    assert!(
        dup_cron_view.get("launch").is_none(),
        "duplicate cron schedules must stay retained rather than collapsing into one"
    );

    // 3. Zoned 15-minute event poll would lose its explicit tz on rebuild -> retained.
    let mut zoned_poll_doc = child_draft_doc();
    zoned_poll_doc["schedules"] = json!([{
        "id": "cal:cal_zoned_poll",
        "name": "Zoned 15m poll",
        "kind": "mission",
        "enabled": true,
        "automationID": "aut_zp",
        "trigger": { "type": "every", "every": "15 minutes", "tz": "Europe/Paris" },
        "conditions": [{ "kind": "github-security-alert", "repository": "org/repo" }]
    }]);
    let zoned_poll_view = project_calendar_view(&zoned_poll_doc, &HashMap::new()).unwrap();
    assert!(
        zoned_poll_view.get("launch").is_none(),
        "zoned 15-minute event poll must stay retained rather than dropping tz"
    );

    // 4. Plain enabled mission cron round-trips cleanly -> projects as editable.
    let mut plain_cron_doc = child_draft_doc();
    plain_cron_doc["schedules"] = json!([{
        "id": "cal:cal_plain_cron",
        "name": "Morning",
        "kind": "mission",
        "enabled": true,
        "automationID": "aut_plain",
        "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" }
    }]);
    let plain_view = project_calendar_view(&plain_cron_doc, &HashMap::new()).unwrap();
    assert_eq!(
        plain_view["launch"]["when"],
        json!([{ "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" }])
    );

    // 5. Enabled mission cron with a supported condition round-trips cleanly -> projects as editable.
    let mut cron_cond_doc = child_draft_doc();
    cron_cond_doc["schedules"] = json!([{
        "id": "cal:cal_cron_cond",
        "name": "Morning gated",
        "kind": "mission",
        "enabled": true,
        "automationID": "aut_gated",
        "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "Europe/Paris" },
        "conditions": [{ "kind": "files-changed", "paths": ["Cargo.toml"] }]
    }]);
    let cron_cond_view = project_calendar_view(&cron_cond_doc, &HashMap::new()).unwrap();
    assert_eq!(
        cron_cond_view["launch"]["when"],
        json!([
            { "kind": "cron", "expression": "0 9 * * *", "zone": "Europe/Paris" },
            { "kind": "files-changed", "paths": ["Cargo.toml"] }
        ])
    );

    // 6. File path with trailing whitespace cannot round-trip literally -> retained.
    let mut trailing_space_doc = child_draft_doc();
    trailing_space_doc["schedules"] = json!([{
        "id": "cal:cal_trail_ws",
        "name": "Trailing space path",
        "kind": "mission",
        "enabled": true,
        "automationID": "aut_ws",
        "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" },
        "conditions": [{ "kind": "files-changed", "paths": ["fixtures/report "] }]
    }]);
    let trailing_view = project_calendar_view(&trailing_space_doc, &HashMap::new()).unwrap();
    assert!(
        trailing_view.get("launch").is_none(),
        "files-changed path with trailing whitespace must stay retained rather than silently trimming"
    );

    // 7. `branch-commits` directory with trailing whitespace cannot round-trip literally -> retained.
    let mut trailing_dir_doc = child_draft_doc();
    trailing_dir_doc["schedules"] = json!([{
        "id": "cal:cal_trail_dir",
        "name": "Trailing space dir",
        "kind": "mission",
        "enabled": true,
        "automationID": "aut_dir_ws",
        "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" },
        "conditions": [{ "kind": "branch-commits", "directory": "/repo/work ", "ref": "refs/heads/main" }]
    }]);
    let trailing_dir_view = project_calendar_view(&trailing_dir_doc, &HashMap::new()).unwrap();
    assert!(
        trailing_dir_view.get("launch").is_none(),
        "branch-commits directory with trailing whitespace must stay retained rather than silently trimming"
    );
}

#[test]
fn calendars_save_preserves_surviving_schedule_id_and_name_when_deleting_a_rule() {
    let branch_cond_stored = json!([{ "kind": "branch-commits", "ref": "refs/heads/main" }]);
    let branch_cond_projected = json!({ "kind": "branch-commits", "directory": "/repo", "ref": "refs/heads/main" });

    // 1. Rune-created 3-rule calendar (`cal:cal_pair` on rule 0): deleting the tagged first rule
    // never renames surviving matched rules, so every survivor keeps its own id, name, trigger,
    // and verbatim stored conditions (preserving its Automation and checkpoints). The calendar
    // view ID falls back to the Mission ID when no rule carries a `cal:` tag.
    let mut tagged_doc = child_draft_doc();
    tagged_doc["projectCanonical"] = json!("/repo");
    tagged_doc["schedules"] = json!([
        {
            "id": "cal:cal_pair",
            "name": "Morning",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_morning",
            "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" },
            "conditions": branch_cond_stored,
            "checkpoints": [{ "key": "branch", "value": "sha_morning" }]
        },
        {
            "id": "sch_noon",
            "name": "Noon",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_noon",
            "trigger": { "type": "cron", "cron": "0 12 * * *", "tz": "UTC" },
            "conditions": branch_cond_stored,
            "checkpoints": [{ "key": "branch", "value": "sha_noon" }]
        },
        {
            "id": "sch_evening",
            "name": "Evening",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_evening",
            "trigger": { "type": "cron", "cron": "0 18 * * *", "tz": "UTC" },
            "conditions": branch_cond_stored,
            "checkpoints": [{ "key": "branch", "value": "sha_evening" }]
        }
    ]);

    let delete_morning = json!({
        "configuration": {
            "title": "Noon and evening",
            "launch": {
                "when": [
                    { "kind": "cron", "expression": "0 12 * * *", "zone": "UTC" },
                    { "kind": "cron", "expression": "0 18 * * *", "zone": "UTC" },
                    branch_cond_projected
                ]
            }
        }
    });
    let update = build_calendar_save_input("msn_child", "cal_pair", &delete_morning, Some(&tagged_doc))
        .unwrap()
        .unwrap();
    let schedules = update["schedules"].as_array().unwrap();
    assert_eq!(schedules.len(), 2);
    assert_eq!(schedules[0]["id"], "sch_noon");
    assert_eq!(schedules[0]["name"], "Noon");
    assert_eq!(schedules[0]["trigger"], json!({ "type": "cron", "cron": "0 12 * * *", "tz": "UTC" }));
    assert_eq!(schedules[0]["conditions"], branch_cond_stored);
    assert_eq!(schedules[1]["id"], "sch_evening");
    assert_eq!(schedules[1]["name"], "Evening");
    assert_eq!(schedules[1]["trigger"], json!({ "type": "cron", "cron": "0 18 * * *", "tz": "UTC" }));
    assert_eq!(schedules[1]["conditions"], branch_cond_stored);
    let mut after_delete = tagged_doc.clone();
    after_delete["schedules"] = Value::Array(schedules.clone());
    assert_eq!(calendar_view_id(&after_delete), Some("msn_child"));

    // 2. Replacing morning with 15:00 puts `cal:cal_pair` on the new unmatched rule while both
    // surviving rules keep their own ids, names, and verbatim conditions (checkpoints preserved).
    let replace_morning = json!({
        "configuration": {
            "title": "Afternoon, noon and evening",
            "launch": {
                "when": [
                    { "kind": "cron", "expression": "0 15 * * *", "zone": "UTC" },
                    { "kind": "cron", "expression": "0 12 * * *", "zone": "UTC" },
                    { "kind": "cron", "expression": "0 18 * * *", "zone": "UTC" },
                    branch_cond_projected
                ]
            }
        }
    });
    let replaced = build_calendar_save_input("msn_child", "cal_pair", &replace_morning, Some(&tagged_doc))
        .unwrap()
        .unwrap();
    let replaced_schedules = replaced["schedules"].as_array().unwrap();
    assert_eq!(replaced_schedules.len(), 3);
    assert_eq!(replaced_schedules[0]["id"], "cal:cal_pair");
    assert_eq!(replaced_schedules[1]["id"], "sch_noon");
    assert_eq!(replaced_schedules[1]["name"], "Noon");
    assert_eq!(replaced_schedules[1]["conditions"], branch_cond_stored);
    assert_eq!(replaced_schedules[2]["id"], "sch_evening");
    assert_eq!(replaced_schedules[2]["name"], "Evening");
    assert_eq!(replaced_schedules[2]["conditions"], branch_cond_stored);

    // 3. Moving the tagged rule away from index 0 still preserves calendar_view_id.
    let mut reordered = tagged_doc.clone();
    reordered["schedules"] = json!([tagged_doc["schedules"][2], tagged_doc["schedules"][0]]);
    assert_eq!(calendar_view_id(&reordered), Some("cal_pair"));

    // 4. Native Mission without a `cal:` tag: deleting the first rule keeps the survivor's own id,
    // name, and verbatim conditions without rewriting its id.
    let mut native_doc = child_draft_doc();
    native_doc["projectCanonical"] = json!("/repo");
    native_doc["schedules"] = json!([
        {
            "id": "sch_morning",
            "name": "Morning",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_m",
            "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" },
            "conditions": branch_cond_stored
        },
        {
            "id": "sch_evening",
            "name": "Evening",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_e",
            "trigger": { "type": "cron", "cron": "0 18 * * *", "tz": "UTC" },
            "conditions": branch_cond_stored
        }
    ]);
    let delete_native_morning = json!({
        "configuration": {
            "title": "Evening only",
            "launch": {
                "when": [
                    { "kind": "cron", "expression": "0 18 * * *", "zone": "UTC" },
                    branch_cond_projected
                ]
            }
        }
    });
    let native_update =
        build_calendar_save_input("msn_child", "msn_child", &delete_native_morning, Some(&native_doc))
            .unwrap()
            .unwrap();
    let native_schedules = native_update["schedules"].as_array().unwrap();
    assert_eq!(native_schedules.len(), 1);
    assert_eq!(native_schedules[0]["id"], "sch_evening");
    assert_eq!(native_schedules[0]["name"], "Evening");
    assert_eq!(native_schedules[0]["conditions"], branch_cond_stored);
}

#[test]
fn calendars_save_rejects_missing_calendar_on_edit_and_creates_only_with_paused() {
    let edit_put = json!({
        "configuration": {
            "title": "Renamed",
            "objective": "Review PRs",
            "launch": {
                "when": [{ "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" }]
            }
        }
    });
    let err = plan_calendar_save("cal_missing", &edit_put, None).unwrap_err();
    assert_eq!(err.0, Status::NOT_FOUND);
    assert_eq!(err.1.0["code"], "calendar-missing");

    let mut create_put = edit_put;
    create_put["paused"] = json!(true);
    let plan = plan_calendar_save("cal_new", &create_put, None).unwrap();
    let CalendarSavePlan::Create(create_input) = plan else {
        panic!("expected Create plan when paused is present");
    };
    assert_eq!(create_input["schedules"][0]["id"], "cal:cal_new");
}

#[test]
fn calendars_save_persists_reordered_cron_schedules_and_keeps_explicit_empty_conditions() {
    let mut stored_doc = child_draft_doc();
    stored_doc["schedules"] = json!([
        {
            "id": "cal:cal_order",
            "name": "Morning",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_m",
            "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" },
            "conditions": []
        },
        {
            "id": "sch_evening",
            "name": "Evening",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_e",
            "trigger": { "type": "cron", "cron": "0 18 * * *", "tz": "UTC" }
        }
    ]);

    // Same order -> unchanged (no-op).
    let same_order = json!({
        "configuration": {
            "launch": {
                "when": [
                    { "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" },
                    { "kind": "cron", "expression": "0 18 * * *", "zone": "UTC" }
                ]
            }
        }
    });
    assert_eq!(
        build_calendar_save_input("msn_child", "cal_order", &same_order, Some(&stored_doc)).unwrap(),
        None
    );

    // Reordered -> saved in the new order, preserving each rule's id, name, and explicit `conditions: []`.
    let reordered = json!({
        "configuration": {
            "launch": {
                "when": [
                    { "kind": "cron", "expression": "0 18 * * *", "zone": "UTC" },
                    { "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" }
                ]
            }
        }
    });
    let update = build_calendar_save_input("msn_child", "cal_order", &reordered, Some(&stored_doc))
        .unwrap()
        .unwrap();
    let schedules = update["schedules"].as_array().unwrap();
    assert_eq!(schedules.len(), 2);
    assert_eq!(schedules[0]["id"], "sch_evening");
    assert_eq!(schedules[0]["name"], "Evening");
    assert!(schedules[0].get("conditions").is_none());
    assert_eq!(schedules[1]["id"], "cal:cal_order");
    assert_eq!(schedules[1]["name"], "Morning");
    assert_eq!(schedules[1].get("conditions"), Some(&json!([])));
}

#[test]
fn calendars_save_treats_whitespace_only_cron_difference_as_unchanged() {
    let mut stored_doc = child_draft_doc();
    stored_doc["schedules"] = json!([{
        "id": "cal:cal_mission_ws",
        "name": "Morning summary",
        "kind": "mission",
        "enabled": true,
        "automationID": "aut_mission_1",
        "trigger": { "type": "cron", "cron": "0  9\t* * *", "tz": "UTC" }
    }]);

    let title_only = json!({
        "configuration": {
            "title": "Renamed summary",
            "launch": {
                "when": [{ "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" }]
            }
        }
    });
    let update = build_calendar_save_input("msn_child", "cal_mission_ws", &title_only, Some(&stored_doc))
        .unwrap()
        .unwrap();
    let obj = update.as_object().unwrap();
    assert_eq!(obj.get("missionID"), Some(&json!("msn_child")));
    assert_eq!(obj.get("title"), Some(&json!("Renamed summary")));
    assert!(
        !obj.contains_key("schedules"),
        "whitespace-only cron difference must not rebuild a stored schedule"
    );

    let changed = json!({
        "configuration": {
            "title": "Renamed summary",
            "launch": {
                "when": [{ "kind": "cron", "expression": "0 10 * * *", "zone": "UTC" }]
            }
        }
    });
    let replaced = build_calendar_save_input("msn_child", "cal_mission_ws", &changed, Some(&stored_doc))
        .unwrap()
        .unwrap();
    let schedules = replaced["schedules"].as_array().unwrap();
    assert_eq!(schedules.len(), 1);
    assert_eq!(schedules[0]["trigger"], json!({ "type": "cron", "cron": "0 10 * * *", "tz": "UTC" }));
}

#[test]
fn calendar_view_omits_launch_for_prompt_and_shell_schedules() {
    let mut prompt_doc = child_draft_doc();
    prompt_doc["schedules"] = json!([{
        "id": "cal:cal_prompt_1",
        "name": "Prompt tick",
        "kind": "prompt",
        "prompt": "Summarize open PRs",
        "enabled": true,
        "automationID": "aut_prompt_1",
        "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" }
    }]);
    let prompt_view = project_calendar_view(&prompt_doc, &HashMap::new()).unwrap();
    assert!(
        prompt_view.get("launch").is_none(),
        "prompt schedules must not project as editable mission launch criteria"
    );
    assert_eq!(prompt_view["rules"].as_array().unwrap().len(), 1);

    let mut shell_doc = child_draft_doc();
    shell_doc["schedules"] = json!([{
        "id": "cal:cal_shell_1",
        "name": "Shell check",
        "kind": "shell",
        "command": "git status",
        "enabled": true,
        "automationID": "aut_shell_1",
        "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" }
    }]);
    let shell_view = project_calendar_view(&shell_doc, &HashMap::new()).unwrap();
    assert!(
        shell_view.get("launch").is_none(),
        "shell schedules must not project as editable mission launch criteria"
    );

    let mut mixed_doc = child_draft_doc();
    mixed_doc["schedules"] = json!([
        {
            "id": "cal:cal_mixed_1",
            "name": "Mission tick",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_m_1",
            "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" }
        },
        {
            "id": "sch_prompt_2",
            "name": "Prompt follow-up",
            "kind": "prompt",
            "prompt": "Check status",
            "enabled": true,
            "automationID": "aut_p_2",
            "trigger": { "type": "cron", "cron": "0 18 * * *", "tz": "UTC" }
        }
    ]);
    let mixed_view = project_calendar_view(&mixed_doc, &HashMap::new()).unwrap();
    assert!(
        mixed_view.get("launch").is_none(),
        "mixed mission + prompt schedules must stay retained rather than dropping the prompt schedule"
    );
}

#[test]
fn calendar_view_projects_event_conditions_live_next_due_and_run_history() {
    use super::super::v2_compat_calendars::AutomationLive;

    let runs: Vec<Value> = (0..25u64)
        .map(|i| {
            json!({
                "id": format!("run_{i}"),
                "trigger": "schedule",
                "status": if i == 23 { "failed" } else { "completed" },
                "startedAt": 1_700_000_000_000u64 + i * 1_000,
                "endedAt": 1_700_000_000_500u64 + i * 1_000,
            })
        })
        .collect();
    let doc = json!({
        "version": 3,
        "id": "msn_dep",
        "projectID": "proj_1",
        "projectCanonical": "D:\\CodeNomad",
        "parentID": Value::Null,
        "rootID": "msn_dep",
        "title": "Admin sécurité · Dependabot",
        "objective": "Watch security PRs and alerts",
        "template": "custom",
        "status": "idle",
        "sessionID": "ses_coord",
        "revision": 9,
        "createdAt": 1_700_000_000_000u64,
        "updatedAt": 1_796_864_202_889u64,
        "nodes": [],
        "runs": runs,
        "schedules": [{
            "id": "cal:msn_cal_dep",
            "name": "Admin sécurité · Dependabot",
            "kind": "mission",
            "enabled": true,
            "trigger": { "type": "every", "every": "15 minutes" },
            "automationID": "aut_dep",
            "conditions": [
                {
                    "kind": "repository-activity",
                    "provider": "github",
                    "host": "github.com",
                    "repository": "NeuralNomadsAI/CodeNomad",
                    "event": "pull-request-opened",
                    "author": "dependabot[bot]",
                },
                {
                    "kind": "github-security-alert",
                    "repository": "neuralnomadsai/codenomad",
                },
                {
                    "kind": "repository-activity",
                    "provider": "github",
                    "host": "github.com",
                    "repository": "NeuralNomadsAI/CodeNomad",
                    "event": "pull-request-opened",
                    "author": "github-actions[bot]",
                },
            ],
            "lastTickAt": 1_796_864_201_310u64,
            "lastOutcome": "waiting",
        }],
    });
    let mut live = HashMap::new();
    live.insert(
        "aut_dep".to_owned(),
        AutomationLive {
            tz: Some("Europe/Paris".to_owned()),
            next_due_at: Some(1_796_865_101_295),
            last_run_at: Some(1_796_864_201_310),
            last_outcome: Some("fired".to_owned()),
            run_count: 4,
        },
    );

    let view = project_calendar_view(&doc, &live).unwrap();
    assert_eq!(view["id"], "msn_cal_dep");
    assert_eq!(view["paused"], false);
    assert_eq!(view["rules"][0]["nextDueAt"], 1_796_865_101_295u64);
    assert_eq!(view["rules"][0]["runCount"], 4);
    assert_eq!(
        view["launch"]["when"],
        json!([
            {
                "kind": "repository-activity",
                "provider": "github",
                "host": "github.com",
                "repository": "NeuralNomadsAI/CodeNomad",
                "event": "pull-request-created",
                "author": "dependabot[bot]",
            },
            {
                "kind": "github-security-alert",
                "repository": "neuralnomadsai/codenomad",
            },
            {
                "kind": "repository-activity",
                "provider": "github",
                "host": "github.com",
                "repository": "NeuralNomadsAI/CodeNomad",
                "event": "pull-request-created",
                "author": "github-actions[bot]",
            },
        ])
    );
    assert_eq!(view["last"]["outcome"], "waiting");
    assert_eq!(view["last"]["missionID"], "msn_dep");
    assert_eq!(view["last"]["coordinatorSessionID"], "ses_coord");
    assert_eq!(view["last"]["launches"], 25);
    assert_eq!(view["last"]["at"], 1_796_864_201_310u64);
    let history = view["last"]["history"].as_array().unwrap();
    assert_eq!(history.len(), 20);
    assert_eq!(history[0]["at"], 1_700_000_005_500u64);
    assert_eq!(history[19]["at"], 1_700_000_024_500u64);

    let summary = project_summary(&doc);
    assert_eq!(summary["status"], "completed");
    assert_eq!(summary["runState"], "running");

    let mut never_ran = doc.clone();
    never_ran["runs"] = json!([]);
    let prepared = project_summary(&never_ran);
    assert_eq!(prepared["status"], "active");
    assert_eq!(prepared["runState"], "prepared");

    let mut paused = doc.clone();
    paused["status"] = json!("paused");
    let paused_view = project_calendar_view(&paused, &live).unwrap();
    assert_eq!(paused_view["paused"], true);
    assert!(paused_view["rules"][0].get("nextDueAt").is_none());
    let paused_between = project_summary(&paused);
    assert_eq!(paused_between["status"], "completed");
    assert_eq!(paused_between["runState"], "running");

    let mut paused_never_ran = never_ran.clone();
    paused_never_ran["status"] = json!("paused");
    let paused_prepared = project_summary(&paused_never_ran);
    assert_eq!(paused_prepared["status"], "active");
    assert_eq!(paused_prepared["runState"], "prepared");

    let mut paused_mid_run = doc.clone();
    paused_mid_run["status"] = json!("paused");
    paused_mid_run["runs"].as_array_mut().unwrap().push(json!({
        "id": "run_active",
        "trigger": "schedule",
        "status": "running",
        "startedAt": 1_796_864_200_000u64,
    }));
    let paused_active = project_summary(&paused_mid_run);
    assert_eq!(paused_active["status"], "active");
    assert_eq!(paused_active["runState"], "paused");

    let mut stopped = doc.clone();
    stopped["status"] = json!("stopped");
    assert!(project_calendar_view(&stopped, &live).is_none());
    let stopped_summary = project_summary(&stopped);
    assert_eq!(stopped_summary["status"], "stopped");
    assert_eq!(stopped_summary["runState"], "stopped");

    let active_create = json!({
        "configuration": {
            "title": "Morning Sync",
            "objective": "Run daily",
            "launch": { "when": [{ "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" }] }
        },
        "paused": false
    });
    assert_eq!(build_calendar_create_input(&active_create, None).unwrap()["start"], false);

    let mut failed_tick = doc.clone();
    failed_tick["schedules"][0]["lastOutcome"] = json!("failed");
    failed_tick["runs"].as_array_mut().unwrap().push(json!({
        "id": "run_skip",
        "trigger": "schedule",
        "status": "skipped",
        "startedAt": 1_796_864_200_000u64,
    }));
    let failed_tick_view = project_calendar_view(&failed_tick, &live).unwrap();
    assert_eq!(failed_tick_view["last"]["outcome"], "unread");
    assert_eq!(failed_tick_view["last"]["launches"], 25);
    assert_eq!(project_summary(&failed_tick)["status"], "completed");

    let mut unmapped = doc;
    unmapped["schedules"][0]["conditions"] = json!([{
        "kind": "repository-activity",
        "provider": "github",
        "host": "github.com",
        "repository": "NeuralNomadsAI/CodeNomad",
        "activity": "all",
    }]);
    let unmapped_view = project_calendar_view(&unmapped, &live).unwrap();
    assert!(unmapped_view.get("launch").is_none());
    assert_eq!(unmapped_view["rules"][0]["nextDueAt"], 1_796_865_101_295u64);

    let mixed_save = json!({
        "configuration": {
            "title": "Cron With Event",
            "objective": "Run only when security alert arrives",
            "launch": {
                "when": [
                    { "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" },
                    { "kind": "github-security-alert", "repository": "org/repo" }
                ]
            }
        }
    });
    let mixed_in = build_calendar_create_input(&mixed_save, Some("cal_mixed")).unwrap();
    let mixed_schedules = mixed_in["schedules"].as_array().unwrap();
    assert_eq!(mixed_schedules.len(), 1);
    assert_eq!(
        mixed_schedules[0]["trigger"],
        json!({ "type": "cron", "cron": "0 9 * * *", "tz": "UTC" })
    );
    assert_eq!(
        mixed_schedules[0]["conditions"],
        json!([{ "kind": "github-security-alert", "repository": "org/repo" }])
    );

    let fallback_cron_save = json!({
        "configuration": {
            "title": "Event Before Cron",
            "objective": "Fallback cron stays unsupported",
            "launch": {
                "when": [
                    { "kind": "github-security-alert", "repository": "org/repo" },
                    { "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" }
                ]
            }
        }
    });
    let fallback_err = build_calendar_create_input(&fallback_cron_save, Some("cal_fallback")).unwrap_err();
    assert_eq!(fallback_err.0, Status::UNPROCESSABLE_ENTITY);
    assert_eq!(fallback_err.1.0["code"], "calendar-unsupported");
}

#[test]
fn control_response_emits_v2_lifecycle_receipt_for_client_settlement() {
    let mut running = parent_doc();
    running["revision"] = json!(5);
    let response = build_control_response(
        &running,
        "proj_1",
        "/repo",
        "/repo",
        "msn_root",
        "start",
        Some("req-123"),
        Some(4),
        None,
        None,
        &json!(["msn_root"]),
    );
    assert_eq!(response["ok"], true);
    let mission = &response["mission"];
    assert_eq!(mission["id"], "msn_root");
    assert_eq!(mission["projectID"], "proj_1");
    assert_eq!(mission["projectCanonical"], "/repo");
    assert_eq!(mission["coordinatorSessionId"], "ses_root");
    assert_eq!(mission["revision"], 5);
    assert_eq!(mission["actors"][0]["kind"], "coordinator");
    assert_eq!(mission["actors"][0]["sessionId"], "ses_root");
    assert_eq!(mission["actors"][0]["location"]["directory"], "/repo");
    let control = &mission["control"];
    assert_eq!(control["missionID"], "msn_root");
    assert_eq!(control["requestID"], "req-123");
    assert_eq!(control["expectedRevision"], 4);
    assert_eq!(control["action"], "start");
    assert!(control.get("graceful").is_none());
    assert_eq!(control["pending"], json!([]));
    assert_eq!(control["unconfirmedReceipts"], 0);
    assert_eq!(control["receipts"], json!([]));
    assert_eq!(control["completedRevision"], 5);

    let pause_resp = build_control_response(
        &running,
        "proj_1",
        "/repo",
        "/repo",
        "msn_root",
        "pause",
        Some("req-456"),
        Some(4),
        Some(true),
        Some("pending:msn_root"),
        &json!(["msn_root"]),
    );
    assert_eq!(pause_resp["mission"]["coordinatorSessionId"], "pending:msn_root");
    assert_eq!(pause_resp["mission"]["actors"][0]["sessionId"], "pending:msn_root");
    assert_eq!(pause_resp["mission"]["control"]["graceful"], true);
}

#[test]
fn restarting_a_blocked_task_does_not_turn_the_blocker_into_progress() {
    let mut doc = parent_doc();
    doc["nodes"][0]["status"] = json!("running");
    doc["nodes"][0]["summary"] = json!("Waiting for approval");
    doc["reports"] = json!([{
        "id":"rpt_block", "nodeKey":"api", "outcome":"blocked",
        "summary":"Waiting for approval", "createdAt":1200
    }]);
    let window = project_task_window(&doc, &json!({"keys":["api"]})).unwrap();
    assert_eq!(window["tasks"][0]["reportCount"], 1);
    assert_eq!(window["reports"][0]["outcome"], "blocked");
    assert_eq!(window["tasks"][0]["status"], "dispatching");

    doc["reports"][0]["outcome"] = json!("progress");
    doc["nodes"][0]["status"] = json!("completed");
    doc["nodes"][0]["summaryStatus"] = json!("completed");
    let window = project_task_window(&doc, &json!({"keys":["api"]})).unwrap();
    assert_eq!(window["tasks"][0]["report"]["outcome"], "completed");
    assert_eq!(window["tasks"][0]["reportCount"], 2);
}

#[test]
fn task_window_keeps_three_recent_reports_and_links_full_progress_history() {
    let mut doc = parent_doc();
    doc["nodes"][0]["status"] = json!("running");
    doc["nodes"][0]["summary"] = json!("Working");
    doc["reports"] = Value::Array((1..=4).map(|i| json!({
        "id": format!("rpt_{i}"), "nodeKey":"api", "outcome":"progress", "summary":"Working",
        "evidence":["proof"], "next":["continue"], "createdAt": i
    })).collect());
    let window = project_task_window(&doc, &json!({"keys":["api"]})).unwrap();
    let task = &window["tasks"][0];
    assert_eq!(task["reportCount"], 4);
    assert_eq!(task["report"]["id"], "rpt_4");
    assert_eq!(task["report"]["outcome"], "progress");
    assert_eq!(window["reports"].as_array().unwrap().len(), 3);
    let history = super::super::v2_compat_content::resolve_task_reports_json(&doc, "api").unwrap();
    assert_eq!(task["bodies"]["reports"], body_descriptor(&history));
    let items: Value = serde_json::from_str(&history).unwrap();
    assert_eq!(items[0]["outcome"], "progress");
    assert_eq!(items[0]["evidence"][0], "proof");
    assert_eq!(items.as_array().unwrap().len(), 4);
    let pinned = project_task_window(&doc, &json!({"keys":["api"], "reportIds":["rpt_1"]})).unwrap();
    assert_eq!(pinned["reports"].as_array().unwrap().len(), 4);

    doc["nodes"][0]["status"] = json!("completed");
    doc["nodes"][0]["summary"] = json!("Shipped");
    doc["nodes"][0]["updatedAt"] = doc["reports"][3]["createdAt"].clone();
    let window = project_task_window(&doc, &json!({"keys":["api"]})).unwrap();
    let task = &window["tasks"][0];
    assert_eq!(task["reportCount"], 5);
    assert_eq!(task["report"]["outcome"], "completed");
    assert_eq!(task["report"]["excerpt"], "Shipped");
    let history = super::super::v2_compat_content::resolve_task_reports_json(&doc, "api").unwrap();
    assert_eq!(task["bodies"]["reports"], body_descriptor(&history));
    let items: Value = serde_json::from_str(&history).unwrap();
    assert_eq!(items[4]["id"], task["report"]["id"]);
}

#[test]
fn task_window_keeps_the_current_result_beside_three_late_reports_and_pins() {
    let mut doc = parent_doc();
    doc["nodes"][0]["status"] = json!("blocked");
    doc["nodes"][0]["summary"] = json!("Waiting");
    doc["reports"] = json!([
        {"id":"current", "nodeKey":"api", "outcome":"blocked", "summary":"Waiting", "createdAt":1500, "late":false},
        {"id":"late_1", "nodeKey":"api", "outcome":"progress", "summary":"One", "createdAt":1501, "late":true},
        {"id":"late_2", "nodeKey":"api", "outcome":"progress", "summary":"Two", "createdAt":1502, "late":true},
        {"id":"late_3", "nodeKey":"api", "outcome":"progress", "summary":"Three", "createdAt":1503, "late":true}
    ]);
    let history = super::super::v2_compat_content::resolve_task_reports_json(&doc, "api").unwrap();
    let items: Vec<Value> = serde_json::from_str(&history).unwrap();
    assert_eq!(items.len(), 4);
    for pins in [json!([]), json!(["current"]), json!(["late_1"]), json!(["late_3"])] {
        let window = project_task_window(&doc, &json!({"keys":["api"], "reportIds":pins})).unwrap();
        let task = &window["tasks"][0];
        let reports = window["reports"].as_array().unwrap();
        assert_eq!(task["status"], "needs-input");
        assert_eq!(task["reportCount"], 4);
        assert_eq!(task["lateReportCount"], 3);
        assert_eq!(task["report"]["id"], "current");
        assert_eq!(task["report"]["excerpt"], "Waiting");
        assert_eq!(task["lateReports"][0]["id"], "late_3");
        assert!(reports.contains(&task["report"]));
        assert!(reports.contains(&task["lateReports"][0]));
        assert_eq!(task["bodies"]["reports"], body_descriptor(&history));
        let ids: Vec<_> = reports.iter().map(|r| r["id"].as_str().unwrap()).collect();
        if pins == json!([]) {
            assert_eq!(ids, ["late_3", "late_2", "current"]);
        } else {
            assert_eq!(ids, ["late_3", "late_2", "late_1", "current"]);
        }
    }
}

#[test]
fn content_response_matches_codenomad_client_envelope_and_refusals() {
    let doc = parent_doc();
    let objective = build_content_response(
        "proj_1",
        "msn_root",
        &doc,
        &HashMap::from([
            ("kind".into(), "mission".into()),
            ("field".into(), "objective".into()),
            ("offset".into(), "0".into()),
        ]),
    );
    assert_eq!(objective["available"], true);
    assert_eq!(objective["version"], 1);
    assert_eq!(objective["projectID"], "proj_1");
    assert_eq!(objective["missionID"], "msn_root");
    assert_eq!(objective["revision"], 4);
    assert!(objective.get("refused").is_none());
    let slice = &objective["content"];
    assert_eq!(slice["kind"], "mission");
    assert_eq!(slice["field"], "objective");
    assert_eq!(slice["text"], "Ship recursive missions");
    assert_eq!(slice["characters"], "Ship recursive missions".encode_utf16().count());
    assert_eq!(slice["digest"], utf16_digest("Ship recursive missions"));
    assert_eq!(slice["offset"], 0);
    assert_eq!(slice["json"], false);
    assert!(slice["next"].is_null());

    let missing_summary = build_content_response(
        "proj_1",
        "msn_root",
        &doc,
        &HashMap::from([("kind".into(), "mission".into()), ("field".into(), "summary".into())]),
    );
    assert_eq!(missing_summary["version"], 1);
    assert_eq!(missing_summary["refused"], "content-not-found");
    assert!(missing_summary.get("content").is_none());

    let stale_digest = build_content_response(
        "proj_1",
        "msn_root",
        &doc,
        &HashMap::from([
            ("kind".into(), "mission".into()),
            ("field".into(), "notes".into()),
            ("digest".into(), "stale".into()),
        ]),
    );
    assert_eq!(stale_digest["refused"], "content-changed");

    let task_brief = build_content_response(
        "proj_1",
        "msn_root",
        &doc,
        &HashMap::from([
            ("kind".into(), "task".into()),
            ("taskKey".into(), "api".into()),
            ("field".into(), "brief".into()),
        ]),
    );
    assert_eq!(task_brief["content"]["taskKey"], "api");
    assert_eq!(task_brief["content"]["text"], "Wire endpoints");

    let report_summary = build_content_response(
        "proj_1",
        "msn_root",
        &doc,
        &HashMap::from([
            ("kind".into(), "report".into()),
            ("reportId".into(), "rep-node_task_1".into()),
            ("field".into(), "summary".into()),
        ]),
    );
    assert_eq!(report_summary["content"]["reportId"], "rep-node_task_1");
    assert_eq!(report_summary["content"]["text"], "Implemented routes");

    let task_reports = build_content_response(
        "proj_1",
        "msn_root",
        &doc,
        &HashMap::from([
            ("kind".into(), "task".into()),
            ("taskKey".into(), "api".into()),
            ("field".into(), "reports".into()),
        ]),
    );
    assert_eq!(task_reports["content"]["json"], true);
    let parsed: Value = serde_json::from_str(task_reports["content"]["text"].as_str().unwrap()).unwrap();
    assert_eq!(parsed[0]["id"], "rep-node_task_1");
    assert_eq!(parsed[0]["summary"], "Implemented routes");

    let mut with_v3_reports = doc;
    with_v3_reports["reports"] = json!([{
        "id": "rpt_real_1",
        "nodeKey": "api",
        "sessionID": "ses_worker_1",
        "outcome": "completed",
        "summary": "Real v3 report summary",
        "artifact": {"kind":"comparison","verdict":"a"},
        "evidence": ["proof-1"],
        "next": ["step-2"],
        "createdAt": 1600
    }]);
    let (tasks, reports, _, _) = project_tasks_and_reports(&with_v3_reports);
    let task = tasks.iter().find(|task| task["key"] == "api").unwrap();
    assert_eq!(task["report"]["id"], "rpt_real_1");
    let report = reports.iter().find(|rep| rep["id"] == task["report"]["id"]).unwrap();
    for field in ["summary", "evidence", "next", "artifact"] {
        let response = build_content_response(
            "proj_1",
            "msn_root",
            &with_v3_reports,
            &HashMap::from([
                ("kind".into(), "report".into()),
                ("reportId".into(), report["id"].as_str().unwrap().into()),
                ("field".into(), field.into()),
            ]),
        );
        assert_eq!(report["bodies"][field], body_descriptor(response["content"]["text"].as_str().unwrap()));
    }
    let v3_task_reports = build_content_response(
        "proj_1",
        "msn_root",
        &with_v3_reports,
        &HashMap::from([
            ("kind".into(), "task".into()),
            ("taskKey".into(), "api".into()),
            ("field".into(), "reports".into()),
        ]),
    );
    let v3_parsed: Value = serde_json::from_str(v3_task_reports["content"]["text"].as_str().unwrap()).unwrap();
    assert_eq!(v3_parsed[0]["id"], "rpt_real_1");
    assert_eq!(v3_parsed[0]["summary"], "Real v3 report summary");
    assert_eq!(v3_parsed[0]["evidence"], json!(["proof-1"]));

    let mut with_emoji = with_v3_reports;
    with_emoji["notes"] = json!("😀ok");
    let mid_surrogate = build_content_response(
        "proj_1",
        "msn_root",
        &with_emoji,
        &HashMap::from([
            ("kind".into(), "mission".into()),
            ("field".into(), "notes".into()),
            ("offset".into(), "1".into()),
        ]),
    );
    assert_eq!(mid_surrogate["refused"], "content-changed");
    let after_emoji = build_content_response(
        "proj_1",
        "msn_root",
        &with_emoji,
        &HashMap::from([
            ("kind".into(), "mission".into()),
            ("field".into(), "notes".into()),
            ("offset".into(), "2".into()),
        ]),
    );
    assert_eq!(after_emoji["content"]["text"], "ok");
    assert_eq!(after_emoji["content"]["characters"], 4);
}

#[test]
fn reassigned_task_projects_only_owned_results_in_both_histories() {
    let mut doc = parent_doc();
    doc["nodes"][0]["sessionID"] = json!("ses_new");
    doc["nodes"][0]["summary"] = json!("Late");
    doc["reports"] = json!([{
        "id":"return", "nodeKey":"api", "sessionID":"ses_worker_1", "outcome":"completed",
        "summary":"Late", "createdAt":1300
    }]);

    // Legacy edits and metadata-only updates can have identical stored text.
    let window = project_task_window(&doc, &json!({"keys":["api"]})).unwrap();
    assert_eq!(window["tasks"][0]["report"]["sessionId"], "ses_worker_1");
    assert_eq!(window["tasks"][0]["reportCount"], 1);
    let history = super::super::v2_compat_content::resolve_task_reports_json(&doc, "api").unwrap();
    let full: Vec<Value> = serde_json::from_str(&history).unwrap();
    assert_eq!(full.len(), 1);
    assert_eq!(full[0]["id"], "return");
    assert_eq!(full[0]["summary"], "Late");

    doc["nodes"][0].as_object_mut().unwrap().remove("summary");
    doc["reports"][0]["late"] = json!(true);
    // Migration can recover a coordinator readout. An explicit rewrite of the same text is a new result.
    for (count, current) in [(1, None), (2, Some("readout")), (3, Some("rep-node_task_1"))] {
        if count == 2 {
            let readout = json!({
                "id":"readout", "nodeKey":"api", "sessionID":"ses_root", "outcome":"completed",
                "summary":"Before", "createdAt":1200, "late":false
            });
            doc["reports"].as_array_mut().unwrap().insert(0, readout);
            doc["nodes"][0]["summary"] = json!("Before");
        } else if count == 3 {
            doc["nodes"][0]["summary"] = json!("Late");
            doc["nodes"][0]["summaryStatus"] = json!("completed");
        }
        let window = project_task_window(&doc, &json!({"keys":["api"]})).unwrap();
        let task = &window["tasks"][0];
        assert_eq!(task["actorSessionId"], "ses_new");
        assert_eq!(window["reports"].as_array().unwrap().len(), count);
        assert_eq!(task["reportCount"], count);
        assert_eq!(task["report"]["id"].as_str(), current);
        assert_eq!(task["lateReportCount"], 1);
        assert_eq!(task["lateReports"][0]["sessionId"], "ses_worker_1");
        if count == 2 {
            assert_eq!(task["report"]["sessionId"], "ses_root");
        } else if count == 3 {
            assert_eq!(task["report"]["sessionId"], "ses_new");
        }
        let history = super::super::v2_compat_content::resolve_task_reports_json(&doc, "api").unwrap();
        let full: Vec<Value> = serde_json::from_str(&history).unwrap();
        assert_eq!(full.len(), count);
        assert_eq!(full.iter().filter(|r| r["late"] == true).count(), 1);
        assert_eq!(full.iter().rev().find(|r| r["late"] == false).and_then(|r| r["id"].as_str()), current);
        assert!(full.iter().any(|r| r["id"] == "return" && r["late"] == true && r["summary"] == "Late"));
    }
}

#[test]
fn cancelled_task_keeps_direct_summary_and_marks_late_reports_in_compact_and_full_history() {
    let mut doc = parent_doc();
    doc["nodes"][0]["status"] = json!("cancelled");
    doc["nodes"][0]["summary"] = json!("Direct summary before cancel");
    doc["nodes"][0]["summaryStatus"] = json!("completed");
    doc["nodes"][0]["updatedAt"] = json!(1500);
    // Cover both an explicit `late: true` report and a legacy v3 report written without the flag.
    doc["reports"] = json!([
        {
            "id": "rpt_late_legacy",
            "nodeKey": "api",
            "sessionID": "ses_worker_1",
            "outcome": "completed",
            "summary": "Legacy late worker output",
            "evidence": [],
            "next": [],
            "createdAt": 1600
        },
        {
            "id": "rpt_late_flagged",
            "nodeKey": "api",
            "sessionID": "ses_worker_1",
            "outcome": "failed",
            "summary": "Flagged late worker output",
            "evidence": [],
            "next": [],
            "createdAt": 1500,
            "late": true
        }
    ]);

    let (tasks, reports, _, _) = project_tasks_and_reports(&doc);
    let task = tasks.iter().find(|t| t["key"] == "api").unwrap();
    assert_eq!(task["status"], "withdrawn");
    assert_eq!(task["reportCount"], 3);
    assert_eq!(task["lateReportCount"], 2);
    assert_eq!(task["report"]["id"], "rep-node_task_1");
    assert_eq!(task["report"]["excerpt"], "Direct summary before cancel");
    assert!(task["report"].get("late").is_none());
    assert_eq!(task["lateReports"].as_array().unwrap().len(), 1);
    assert_eq!(task["lateReports"][0]["id"], "rpt_late_flagged");
    assert_eq!(task["lateReports"][0]["late"], true);
    for id in ["rpt_late_legacy", "rpt_late_flagged"] {
        let rep = reports.iter().find(|r| r["id"] == id).unwrap();
        assert_eq!(rep["late"], true);
    }
    let direct = reports.iter().find(|r| r["id"] == "rep-node_task_1").unwrap();
    assert!(direct.get("late").is_none());
    assert_eq!(direct["excerpt"], "Direct summary before cancel");

    let full_resp = build_content_response(
        "proj_1",
        "msn_root",
        &doc,
        &HashMap::from([
            ("kind".into(), "task".into()),
            ("taskKey".into(), "api".into()),
            ("field".into(), "reports".into()),
        ]),
    );
    let full: Vec<Value> = serde_json::from_str(full_resp["content"]["text"].as_str().unwrap()).unwrap();
    assert_eq!(full.len(), 3);
    assert_eq!(full[0]["id"], "rpt_late_legacy");
    assert_eq!(full[0]["late"], true);
    assert_eq!(full[1]["id"], "rpt_late_flagged");
    assert_eq!(full[1]["late"], true);
    assert_eq!(full[2]["id"], "rep-node_task_1");
    assert_eq!(full[2]["late"], false);
    assert_eq!(full[2]["summary"], "Direct summary before cancel");
}
