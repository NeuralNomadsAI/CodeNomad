use super::*;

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
    doc["reports"] = Value::Array(
        (1..=4)
            .map(|i| {
                json!({
                    "id": format!("rpt_{i}"), "nodeKey":"api", "outcome":"progress", "summary":"Working",
                    "evidence":["proof"], "next":["continue"], "createdAt": i
                })
            })
            .collect(),
    );
    let window = project_task_window(&doc, &json!({"keys":["api"]})).unwrap();
    let task = &window["tasks"][0];
    assert_eq!(task["reportCount"], 4);
    assert_eq!(task["report"]["id"], "rpt_4");
    assert_eq!(task["report"]["outcome"], "progress");
    assert_eq!(window["reports"].as_array().unwrap().len(), 3);
    let history = super::super::super::v2_compat_content::resolve_task_reports_json(&doc, "api").unwrap();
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
    let history = super::super::super::v2_compat_content::resolve_task_reports_json(&doc, "api").unwrap();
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
    let history = super::super::super::v2_compat_content::resolve_task_reports_json(&doc, "api").unwrap();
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
    let history = super::super::super::v2_compat_content::resolve_task_reports_json(&doc, "api").unwrap();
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
        let history = super::super::super::v2_compat_content::resolve_task_reports_json(&doc, "api").unwrap();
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
