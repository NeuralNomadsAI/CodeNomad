use super::*;
use std::collections::BTreeSet;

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

fn build_list_page_envelope(source: &str, project: &str, all_rows: &[String], req: &Value) -> Value {
    let start = req["window"]["offset"].as_u64().unwrap_or(0).min(all_rows.len() as u64) as usize;
    let end = (start + PANEL_PAGE_LIMIT).min(all_rows.len());
    list_window(source, project, &all_rows[start..end], all_rows.len(), &rows_digest(all_rows), req)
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
fn v2_compat_ignores_retired_nodes_in_summary_tasks_dependents_and_marks() {
    let mut doc = parent_doc();
    let baseline = project_summary(&doc);
    doc["nodes"].as_array_mut().unwrap().push(json!({
        "id": "node_old",
        "key": "old",
        "kind": "task",
        "title": "Old",
        "brief": "Dropped",
        "role": "developer",
        "status": "completed",
        "retired": true,
        "blockedBy": ["api"],
        "sessionID": "ses_old",
        "createdAt": 1150,
        "updatedAt": 1800
    }));

    let summary = project_summary(&doc);
    assert_eq!(summary["taskCount"], baseline["taskCount"]);
    assert_eq!(summary["actorCount"], baseline["actorCount"]);

    let (tasks, _reports, counts, _order) = project_tasks_and_reports(&doc);
    assert_eq!(tasks.len(), 2);
    assert!(tasks.iter().all(|task| task["key"] != "old"));
    let api = tasks.iter().find(|task| task["key"] == "api").unwrap();
    assert_eq!(api["dependents"], 1);
    assert_eq!(counts.values().filter_map(Value::as_u64).sum::<u64>(), 2);

    let marks_env = super::super::panel::build_task_marks_envelope("proj_1", "msn_root", &doc, &json!({}));
    assert_eq!(marks_env["window"]["total"], 2);
    let pieces = marks_env["page"]["pieces"].as_array().unwrap();
    assert_eq!(pieces.len(), 2);
    for piece in pieces {
        let mark: Value = serde_json::from_str(piece["text"].as_str().unwrap()).unwrap();
        assert_ne!(mark["key"], "old");
    }
}
