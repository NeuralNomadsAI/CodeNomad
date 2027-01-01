use super::*;

fn scheduled() -> Value {
    let mut doc = parent_doc();
    doc["schedules"] = child_draft_doc()["schedules"].take();
    doc["schedules"][0]["kind"] = json!("mission");
    doc["schedules"][0]["id"] = json!("cal:cal_daily");
    doc
}

fn paused_pass(programmed: bool) -> Value {
    let mut doc = if programmed { scheduled() } else { parent_doc() };
    doc["status"] = json!("paused");
    doc["revision"] = json!(if programmed { 5 } else { 3 });
    doc["runs"] = json!([{"id":"run_1","trigger":"manual","startedAt":1200,"status":"running"}]);
    doc
}

fn finish_pass(doc: &mut Value, outcome: &str) {
    let programmed = !doc["schedules"].as_array().unwrap().is_empty();
    doc["status"] = json!(if programmed { "idle" } else { outcome });
    doc["revision"] = json!(if programmed { 11 } else { 8 });
    doc["runs"][0]["status"] = json!(outcome);
    doc["runs"][0]["endedAt"] = json!(1900);
}

fn startable(programmed: bool) -> Value {
    let mut doc = if programmed { scheduled() } else { parent_doc() };
    doc["status"] = json!(if programmed { "idle" } else { "draft" });
    doc["runs"] = json!([]);
    doc["launches"] = json!(0);
    doc
}

fn settle_start(doc: &mut Value, outcome: &str) {
    doc["launches"] = json!(1);
    doc["runs"] = json!([{"id":"run_new","trigger":"manual","startedAt":1200}]);
    finish_pass(doc, outcome);
}

#[tokio::test]
async fn manual_start_settled_before_reply_has_one_exact_receipt() {
    for programmed in [false, true] {
        for outcome in ["completed", "failed"] {
            let bridge =
                Bridge::with_control(startable(programmed), true, move |_, doc| settle_start(doc, outcome)).await;
            let request = json!({"requestId":"req-start","expectedRevision":4,"action":"start"});
            let (status, ack) = bridge.send(Method::POST, "/msn_root/control", request.clone()).await;
            assert_eq!(status, Status::OK, "{programmed} {outcome}: {ack}");
            let revision = if programmed { 11 } else { 8 };
            assert_eq!(ack["mission"]["status"], outcome);
            assert_eq!(ack["mission"]["revision"], revision);
            assert_eq!(ack["mission"]["coordinatorSessionId"], "ses_root");
            assert_eq!(ack["mission"]["control"]["completedRevision"], revision);
            let (status, page) = bridge
                .send(Method::POST, "/panel-page", json!({"source":"mission","missionID":"msn_root","header":true}))
                .await;
            assert_eq!(status, Status::OK);
            let header: Value = serde_json::from_str(page["page"]["pieces"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(header["control"]["requestID"], "req-start");
            assert_eq!(header["control"]["completedRevision"], revision);
            assert_eq!(bridge.send(Method::POST, "/msn_root/control", request).await.1, ack);
            let calls = bridge.calls.lock().unwrap();
            assert!(!calls.iter().any(|(op, _)| op == "inventory"));
            let controls: Vec<_> = calls.iter().filter(|(op, _)| op == "control").collect();
            assert_eq!(controls.len(), 1);
            assert_eq!(controls[0].1["action"], "start");
            assert_eq!(controls[0].1["expectedRevision"], 4);
        }
    }
}

#[tokio::test]
async fn manual_start_with_first_session_replays_the_pending_target_and_binds_the_real_session() {
    for outcome in ["running", "completed", "failed"] {
        let mut before = startable(false);
        before.as_object_mut().unwrap().remove("sessionID");
        let bridge = Bridge::with_control(before, true, move |_, doc| {
            doc["sessionID"] = json!("ses_first");
            if outcome == "running" {
                doc["launches"] = json!(1);
                doc["runs"] = json!([{"id":"run_new","trigger":"manual","startedAt":1200,"status":"running"}]);
            } else {
                settle_start(doc, outcome);
            }
        })
        .await;
        let request = json!({"requestId":"req-first","expectedRevision":4,"action":"start"});
        let (status, ack) = bridge.send(Method::POST, "/msn_root/control", request.clone()).await;
        assert_eq!(status, Status::OK, "{outcome}: {ack}");
        assert_eq!(ack["mission"]["coordinatorSessionId"], "pending:msn_root");
        assert_eq!(ack["mission"]["actors"][0]["sessionId"], "pending:msn_root");
        for _ in 0..2 {
            assert_eq!(bridge.send(Method::POST, "/msn_root/control", request.clone()).await.1, ack);
        }
        let (status, page) = bridge
            .send(Method::POST, "/panel-page", json!({"source":"mission","missionID":"msn_root","header":true}))
            .await;
        assert_eq!(status, Status::OK);
        let header: Value = serde_json::from_str(page["page"]["pieces"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(header["root"]["coordinatorSessionId"], "ses_first");
        assert_eq!(header["control"]["requestID"], "req-first");
        assert_eq!(bridge.calls.lock().unwrap().iter().filter(|(op, _)| op == "control").count(), 1);
    }
}

#[tokio::test]
async fn resumed_pass_settled_during_control_publishes_the_final_revision() {
    for (programmed, expected, revision, outcome) in
        [(false, 3, 8, "completed"), (true, 5, 11, "completed"), (true, 5, 11, "failed")]
    {
        let bridge =
            Bridge::with_control(paused_pass(programmed), false, move |_, doc| finish_pass(doc, outcome)).await;
        let request = json!({"requestId":"req-start","expectedRevision":expected,"action":"start"});
        let (status, ack) = bridge.send(Method::POST, "/msn_root/control", request.clone()).await;
        assert_eq!(status, Status::OK, "{ack}");
        let mission = &ack["mission"];
        assert_eq!(mission["status"], outcome);
        assert_eq!(mission["revision"], revision);
        assert_eq!(mission["coordinatorSessionId"], "ses_root");
        assert_eq!(mission["control"]["completedRevision"], revision);
        assert_eq!(mission["control"]["action"], "start");
        let (status, page) = bridge
            .send(Method::POST, "/panel-page", json!({"source":"mission","missionID":"msn_root","header":true}))
            .await;
        assert_eq!(status, Status::OK);
        let header: Value = serde_json::from_str(page["page"]["pieces"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(header["root"]["revision"], revision);
        assert_eq!(header["control"]["requestID"], "req-start");
        assert_eq!(header["control"]["expectedRevision"], expected);
        assert_eq!(header["control"]["completedRevision"], revision);
        assert_eq!(bridge.send(Method::POST, "/msn_root/control", request).await.1, ack);
        {
            let calls = bridge.calls.lock().unwrap();
            let controls: Vec<_> = calls.iter().filter(|(op, _)| op == "control").collect();
            assert_eq!(controls.len(), 1);
            assert_eq!(controls[0].1["action"], "resume");
            assert_eq!(controls[0].1["compact"], true);
            assert_eq!(controls[0].1["expectedRevision"], expected);
        }
        if programmed {
            let condition = json!({"missionID":"msn_root","expectedRevision":revision});
            let (status, list) = bridge.send(Method::POST, "/calendars/cal_daily/resume", condition).await;
            assert_eq!(status, Status::OK, "{list}");
            assert_eq!(list["calendars"][0]["paused"], false);
        }
    }
}

#[tokio::test]
async fn unfinished_stop_stays_actionable_between_scheduled_passes() {
    let mut doc = scheduled();
    doc["status"] = json!("paused");
    doc["runs"] = json!([{"status":"completed"}]);
    doc["stopPending"] = json!(true);
    let bridge = Bridge::new(doc).await;
    let (status, page) = bridge
        .send(Method::POST, "/panel-page", json!({"source":"mission","missionID":"msn_root","header":true}))
        .await;
    assert_eq!(status, Status::OK);
    let header: Value = serde_json::from_str(page["page"]["pieces"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(header["root"]["status"], "active");
    assert_eq!(header["root"]["runState"], "paused");
    assert_eq!(header["root"]["stopPending"], true);
    assert!(header["control"].is_null());
    assert!(bridge.calls.lock().unwrap()[0].1["panel"] == true);
}

#[tokio::test]
async fn deleting_a_calendar_cannot_stop_a_pass_started_after_unscheduling() {
    let mut doc = scheduled();
    doc["status"] = json!("paused");
    doc["runs"] = json!([]);
    let bridge = Bridge::new(doc).await;
    let (status, body) = bridge.send(Method::DELETE, "/calendars/cal_daily", Value::Null).await;
    assert_eq!(status, Status::CONFLICT);
    assert_eq!(body["code"], "revision-conflict");
    let calls = bridge.calls.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[1].0, "update");
    assert_eq!(calls[1].1["expectedRevision"], 4);
    assert_eq!(calls[2].1["action"], "stop");
    assert_eq!(calls[2].1["expectedRevision"], 5);
}

#[tokio::test]
async fn discovering_a_one_time_mission_reads_only_its_calendar() {
    let bridge = Bridge::new(parent_doc()).await;
    assert_eq!(targeted_calendars(&bridge).await, json!({"calendars":[]}));
    let calls = bridge.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1["missionID"], "msn_root");
}

async fn targeted_calendars(bridge: &Bridge) -> Value {
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("{}/calendars", bridge.url))
        .header("x-codenomad-calendar-mission", URL_SAFE_NO_PAD.encode("msn_root"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), Status::OK);
    response.json().await.unwrap()
}

#[tokio::test]
async fn graceful_pause_survives_a_worker_report_without_reusing_the_control_receipt() {
    let mut doc = parent_doc();
    doc["nodes"][0]["status"] = json!("running");
    let mut second = doc["nodes"][0].clone();
    second["key"] = json!("other");
    second["id"] = json!("node_task_2");
    second["sessionID"] = json!("ses_worker_2");
    doc["nodes"].as_array_mut().unwrap().push(second);
    let bridge = Bridge::with_readback(doc, false, |mission| {
        mission["revision"] = json!(6);
        mission["nodes"][0]["status"] = json!("completed");
        mission["reports"] = json!([{"id":"rpt_done","nodeKey":"api","outcome":"completed","summary":"Done"}]);
    })
    .await;
    let (status, ack) = bridge
        .send(
            Method::POST,
            "/msn_root/control",
            json!({"requestId":"req-pause","expectedRevision":4,"action":"pause","graceful":true}),
        )
        .await;
    assert_eq!(status, Status::OK);
    assert_eq!(ack["mission"]["control"]["completedRevision"], 5);
    let (status, page) = bridge
        .send(Method::POST, "/panel-page", json!({"source":"mission","missionID":"msn_root","header":true}))
        .await;
    assert_eq!(status, Status::OK);
    let header: Value = serde_json::from_str(page["page"]["pieces"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(header["root"]["revision"], 6);
    assert!(header["control"].is_null());
    assert_eq!(header["root"]["gracefulPause"], true);
    assert_eq!(header["root"]["runningTaskSessionIDs"], json!(["ses_worker_2"]));
}

#[test]
fn graceful_pause_includes_unique_running_workers_beyond_the_first_task_page() {
    let mut doc = parent_doc();
    doc["status"] = json!("paused");
    doc["gracefulPause"] = json!(true);
    let nodes = doc["nodes"].as_array_mut().unwrap();
    for i in nodes.len()..52 {
        nodes.push(json!({
            "id":format!("node_{i}"), "key":format!("task_{i}"), "kind":"task",
            "status":if i < 50 {"completed"} else {"running"},
            "sessionID":"ses_late"
        }));
    }
    for id in ["", "global", "ses_root", "ses bad", &"x".repeat(241)] {
        nodes.push(json!({"kind":"task", "status":"running", "sessionID":id}));
    }
    let header = project_map_header(&doc, "proj_1", "/repo", "/repo");
    assert_eq!(header["tasks"]["page"]["end"], 50);
    assert_eq!(header["root"]["runningTaskSessionIDs"], json!(["ses_late"]));
    assert!(project_summary(&doc).get("runningTaskSessionIDs").is_none());
}

#[test]
fn pause_worker_hints_require_a_current_graceful_pause() {
    let mut doc = parent_doc();
    doc["nodes"][0]["status"] = json!("running");
    for (status, graceful) in [("paused", false), ("running", true), ("stopped", true)] {
        doc["status"] = json!(status);
        doc["gracefulPause"] = json!(graceful);
        let header = project_map_header(&doc, "proj_1", "/repo", "/repo");
        assert!(header["root"].get("gracefulPause").is_none());
        assert!(header["root"].get("runningTaskSessionIDs").is_none());
    }
}

#[tokio::test]
async fn spent_one_shot_keeps_the_adjacent_cron_available() {
    let mut doc = scheduled();
    doc["schedules"].as_array_mut().unwrap().push(json!({
        "id":"once", "kind":"mission", "enabled":true, "name":"Once", "lastTickAt":1000, "lastOutcome":"fired",
        "trigger":{"type":"at", "at":"2001-01-01T10:00", "tz":"Europe/Paris"}
    }));
    let bridge = Bridge::new(doc).await;
    let (status, body) = bridge.send(Method::GET, "/calendars", Value::Null).await;
    assert_eq!(status, Status::OK, "{body}");
    let rules = &body["calendars"][0]["rules"];
    assert_eq!(rules[0]["automationID"], "aut_child_0");
    assert_eq!(rules[1]["automationID"], "pending:1");
    assert!(rules[1].get("nextDueAt").is_none());
    assert_eq!(bridge.send(Method::POST, "/calendars/cal_daily/resume", Value::Null).await.0, Status::OK);
}

#[tokio::test]
async fn a_cron_with_no_next_launch_keeps_the_calendar_list_readable() {
    let mut doc = scheduled();
    // February 29 on a Sunday comes back 28 years later: after it fires, the engine finds no next launch.
    doc["schedules"].as_array_mut().unwrap().push(json!({
        "id":"rare", "kind":"mission", "enabled":true, "name":"Rare", "lastTickAt":1000, "lastOutcome":"fired",
        "trigger":{"type":"cron", "cron":"0 0 29 2 */7", "tz":"UTC"}
    }));
    let (status, body) = Bridge::new(doc).await.send(Method::GET, "/calendars", Value::Null).await;
    assert_eq!(status, Status::OK, "{body}");
    assert_eq!(body["calendars"][0]["rules"][1]["automationID"], "pending:1");
}

fn calendar_peer() -> Value {
    let mut peer = startable(true);
    peer["id"] = json!("msn_good");
    peer["schedules"][0]["id"] = json!("sch_0");
    peer["schedules"][0]["automationID"] = json!("aut_good");
    peer
}

#[tokio::test]
async fn disabled_empty_triggers_leave_the_neighbor_and_pause_available() {
    let mut doc = startable(true);
    for trigger in [json!({"type":"every","every":""}), json!({"type":"cron","cron":"","tz":"UTC"})] {
        doc["schedules"].as_array_mut().unwrap().push(json!({
            "id":trigger["type"], "name":"Disabled", "kind":"mission", "enabled":false, "trigger":trigger
        }));
    }
    let bridge = Bridge::with_inventory(doc, vec![calendar_peer()], false, |_, doc| {
        doc["schedules"][0].as_object_mut().unwrap().remove("automationID");
    })
    .await;
    let (status, list) = bridge.send(Method::GET, "/calendars", Value::Null).await;
    assert_eq!(status, Status::OK, "{list}");
    assert_eq!(list["calendars"][0]["rules"][0]["automationID"], "aut_good");
    let row = &list["calendars"][1];
    assert_eq!(row["rules"].as_array().unwrap().len(), 1);
    assert_eq!(row["rules"][0]["automationID"], "aut_child_0");
    assert_eq!(targeted_calendars(&bridge).await, json!({"calendars":[row]}));
    let condition = json!({"missionID":"msn_root","expectedRevision":4});
    let (status, paused) = bridge.send(Method::POST, "/calendars/cal_daily/pause", condition).await;
    assert_eq!(status, Status::OK, "{paused}");
    assert_eq!(paused["calendars"][0]["paused"], true);
    assert_eq!(paused["calendars"][0]["rules"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn stale_calendar_pause_never_mutates_a_newer_mission() {
    let bridge = Bridge::new(scheduled()).await;
    let (status, body) = bridge
        .send(Method::POST, "/calendars/cal_daily/pause", json!({"missionID":"msn_root","expectedRevision":3}))
        .await;
    assert_eq!(status, Status::CONFLICT);
    assert_eq!(body["code"], "revision-conflict");
    assert!(!bridge.calls.lock().unwrap().iter().any(|(op, _)| op == "control"));
}

#[tokio::test]
async fn rebound_calendar_resume_never_targets_another_mission() {
    let mut doc = scheduled();
    doc["status"] = json!("paused");
    let bridge = Bridge::new(doc).await;
    let (status, body) = bridge
        .send(Method::POST, "/calendars/cal_daily/resume", json!({"missionID":"msn_other","expectedRevision":4}))
        .await;
    assert_eq!(status, Status::CONFLICT);
    assert_eq!(body["code"], "revision-conflict");
    assert!(!bridge.calls.lock().unwrap().iter().any(|(op, _)| op == "control"));
}

#[tokio::test]
async fn an_incomplete_calendar_condition_is_not_an_unconditional_control() {
    let bridge = Bridge::new(scheduled()).await;
    let (status, _) = bridge.send(Method::POST, "/calendars/cal_daily/pause", json!({"missionID":"msn_root"})).await;
    assert_eq!(status, Status::BAD_REQUEST);
    assert!(!bridge.calls.lock().unwrap().iter().any(|(op, _)| op == "control"));
}

#[tokio::test]
async fn calendar_pause_still_accepts_no_body_or_a_matching_condition() {
    for body in [Value::Null, json!({"missionID":"msn_root","expectedRevision":4})] {
        let bridge = Bridge::new(scheduled()).await;
        let (status, list) = bridge.send(Method::POST, "/calendars/cal_daily/pause", body).await;
        assert_eq!(status, Status::OK);
        assert_eq!(list["calendars"][0]["paused"], true);
        let calls = bridge.calls.lock().unwrap();
        let (_, control) = calls.iter().find(|(op, _)| op == "control").unwrap();
        assert_eq!(control["expectedRevision"], 4);
        assert_eq!(control["missionID"], "msn_root");
        assert_eq!(control["graceful"], true);
    }
}

#[tokio::test]
async fn the_calendar_step_can_confirm_an_already_resumed_mission_at_the_same_revision() {
    let bridge = Bridge::new(scheduled()).await;
    let (status, list) = bridge
        .send(Method::POST, "/calendars/cal_daily/resume", json!({"missionID":"msn_root","expectedRevision":4}))
        .await;
    assert_eq!(status, Status::OK);
    assert_eq!(list["calendars"][0]["paused"], false);
}

#[tokio::test]
async fn only_an_explicit_mission_rpc_absence_can_settle_delete() {
    let bridge = Bridge::new(parent_doc()).await;
    for (id, missing) in [("msn_unavailable", false), ("msn_absent", true)] {
        let (status, body) = bridge
            .send(
                Method::DELETE,
                &format!("/{id}"),
                json!({
                    "requestId":"req-delete","expectedRevision":4,"deleteManagedSessions":false
                }),
            )
            .await;
        assert_eq!(status, Status::NOT_FOUND);
        assert_eq!(body["code"] == "mission-not-found", missing, "{id}: {body}");
    }
    assert!(!bridge.calls.lock().unwrap().iter().any(|(op, _)| op == "delete"));
}
