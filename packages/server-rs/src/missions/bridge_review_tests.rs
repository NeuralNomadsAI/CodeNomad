use super::*;

#[path = "bridge_registration_tests.rs"]
mod registration;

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
async fn manual_start_at_the_launch_limit_can_finish_before_reply() {
    for outcome in ["completed", "failed"] {
        let mut before = startable(true);
        before["launchLimit"] = json!(1);
        let bridge = Bridge::with_control(before, true, move |_, doc| {
            settle_start(doc, outcome);
            doc["schedules"][0]["enabled"] = json!(false);
            doc["schedules"][0].as_object_mut().unwrap().remove("automationID");
            doc["status"] = json!(outcome);
        })
        .await;
        let request = json!({"requestId":"req-last","expectedRevision":4,"action":"start"});
        let (status, ack) = bridge.send(Method::POST, "/msn_root/control", request.clone()).await;
        assert_eq!(status, Status::OK, "{ack}");
        assert_eq!(ack["mission"]["status"], outcome);
        assert_eq!(ack["mission"]["control"]["completedRevision"], 11);
        assert_eq!(targeted_calendars(&bridge).await, json!({"calendars":[]}));
        assert_eq!(bridge.send(Method::POST, "/msn_root/control", request).await.1, ack);
    }
}

#[tokio::test]
async fn manual_start_survives_a_deadline_tick_during_delivery() {
    for outcome in ["running", "completed", "failed"] {
        let mut before = startable(true);
        before["launchEndsAt"] = json!(1500);
        let bridge = Bridge::with_control(before, true, move |_, doc| {
            settle_start(doc, outcome);
            doc["status"] = json!(outcome);
            if outcome == "running" {
                doc["runs"][0].as_object_mut().unwrap().remove("endedAt");
            }
            let rule = &mut doc["schedules"][0];
            rule["enabled"] = json!(false);
            rule["lastTickAt"] = json!(1500);
            rule["lastOutcome"] = json!("skipped");
            rule.as_object_mut().unwrap().remove("automationID");
        })
        .await;
        let request = json!({"requestId":"req-deadline","expectedRevision":4,"action":"start"});
        let (status, ack) = bridge.send(Method::POST, "/msn_root/control", request.clone()).await;
        assert_eq!(status, Status::OK, "{outcome}: {ack}");
        assert_eq!(ack["mission"]["status"], if outcome == "running" { "active" } else { outcome });
        assert_eq!(ack["mission"]["control"]["completedRevision"], 11);
        assert_eq!(bridge.send(Method::POST, "/msn_root/control", request).await.1, ack);
        assert_eq!(bridge.calls.lock().unwrap().iter().filter(|(op, _)| op == "control").count(), 1);
    }
}

#[tokio::test]
async fn manual_start_needs_an_unchanged_deadline_and_a_new_expiration_tick() {
    for (path, value) in [
        ("/launchEndsAt", json!(1400)),
        ("/runs/0/startedAt", json!(1500)),
        ("/schedules/0/lastTickAt", json!(1499)),
        ("/schedules/0/lastTickAt", json!(2001)),
        ("/schedules/0/lastOutcome", json!("waiting")),
        ("/schedules/0/id", json!("other")),
        ("/schedules/0/trigger/cron", json!("0 11 * * *")),
        ("/schedules", json!([])),
        ("/schedules/0/enabled", json!(true)),
        ("/sessionID", json!("ses_other")),
    ] {
        let mut before = startable(true);
        before["launchEndsAt"] = json!(1500);
        let bridge = Bridge::with_control(before, true, move |_, doc| {
            settle_start(doc, "failed");
            doc["status"] = json!("failed");
            let rule = &mut doc["schedules"][0];
            rule["enabled"] = json!(false);
            rule["lastTickAt"] = json!(1500);
            rule["lastOutcome"] = json!("skipped");
            *doc.pointer_mut(path).unwrap() = value.clone();
        })
        .await;
        let request = json!({"requestId":"req-deadline","expectedRevision":4,"action":"start"});
        let (status, ack) = bridge.send(Method::POST, "/msn_root/control", request).await;
        assert_eq!(status, Status::BAD_GATEWAY, "{path}: {ack}");
    }
}

#[tokio::test]
async fn manual_start_cannot_lose_or_replace_rules_under_cover_of_a_limit() {
    for (limit, path, value) in [
        (2, "/schedules/0/enabled", json!(false)),
        (1, "/launchLimit", json!(2)),
        (1, "/schedules", json!([])),
        (1, "/schedules/0/id", json!("sch_other")),
        (1, "/schedules/0/trigger/cron", json!("0 12 * * *")),
        (1, "/schedules/0/enabled", json!(true)),
        (1, "/status", json!("idle")),
        (1, "/status", json!("failed")),
    ] {
        let mut before = startable(true);
        before["launchLimit"] = json!(limit);
        let bridge = Bridge::with_control(before, true, move |_, doc| {
            settle_start(doc, "completed");
            doc["schedules"][0]["enabled"] = json!(false);
            doc["status"] = json!("completed");
            *doc.pointer_mut(path).unwrap() = value.clone();
        })
        .await;
        let request = json!({"requestId":"req-last","expectedRevision":4,"action":"start"});
        let (status, body) = bridge.send(Method::POST, "/msn_root/control", request).await;
        assert_eq!(status, Status::BAD_GATEWAY, "{path}: {body}");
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
async fn manual_start_with_first_session_can_settle_and_cannot_replay_after_session_change() {
    let mut before = startable(true);
    before.as_object_mut().unwrap().remove("sessionID");
    let bridge = Bridge::with_control(before, true, |method, doc| {
        doc["sessionID"] = json!(if method == "document" { "ses_replaced" } else { "ses_first" });
        settle_start(doc, "failed");
    })
    .await;
    let request = json!({"requestId":"req-first","expectedRevision":4,"action":"start"});
    let (status, ack) = bridge.send(Method::POST, "/msn_root/control", request.clone()).await;
    assert_eq!(status, Status::OK, "{ack}");
    assert_eq!(ack["mission"]["status"], "failed");
    let (status, body) = bridge.send(Method::POST, "/msn_root/control", request).await;
    assert_eq!(status, Status::CONFLICT);
    assert_eq!(body["code"], "revision-conflict");
}

#[tokio::test]
async fn manual_start_needs_a_new_settled_pass_in_the_same_mission() {
    for (path, value) in [
        ("/id", json!("msn_other")),
        ("/createdAt", json!(1500)),
        ("/sessionID", json!("ses_other")),
        ("/revision", json!(4)),
        ("/revision", json!(JS_MAX + 1)),
        ("/launches", json!(0)),
        ("/launches", json!(2)),
        ("/runs", json!([])),
        ("/runs/0/id", json!("")),
        ("/runs/0/trigger", json!("schedule")),
        ("/runs/0/endedAt", Value::Null),
        ("/runs/0/endedAt", json!(1199)),
        ("/runs/0/status", json!("running")),
        ("/runs/0/status", json!("failed")),
        ("/status", json!("running")),
        ("/status", json!("stopped")),
        ("/status", json!("idle")),
    ] {
        let bridge = Bridge::with_control(startable(false), true, move |_, doc| {
            settle_start(doc, "completed");
            *doc.pointer_mut(path).unwrap() = value.clone();
        })
        .await;
        let request = json!({"requestId":"req-start","expectedRevision":4,"action":"start"});
        let (status, body) = bridge.send(Method::POST, "/msn_root/control", request).await;
        assert_eq!(status, Status::BAD_GATEWAY, "{path}: {body}");
    }
}

#[tokio::test]
async fn manual_start_after_failure_requires_a_distinct_pass_even_with_the_same_outcome() {
    for new_id in ["run_new", "run_retry"] {
        let mut before = startable(false);
        settle_start(&mut before, "failed");
        let bridge = Bridge::with_control(before, true, move |_, doc| {
            doc["status"] = json!("failed");
            doc["revision"] = json!(10);
            doc["launches"] = json!(2);
            doc["runs"].as_array_mut().unwrap().push(json!({
                "id":new_id, "trigger":"manual", "status":"failed", "startedAt":2000, "endedAt":2001
            }));
        })
        .await;
        let recover = json!({"expectedRevision":8,"target":"coordinator"});
        let (status, ack) = bridge.send(Method::POST, "/msn_root/recover", recover).await;
        if new_id == "run_new" {
            assert_eq!(status, Status::BAD_GATEWAY, "{ack}");
        } else {
            assert_eq!(status, Status::OK, "{ack}");
            assert_eq!(ack["admitted"], true);
            assert_eq!(ack["mission"]["status"], "failed");
        }
    }
}

#[tokio::test]
async fn manual_start_can_settle_when_the_oldest_pass_leaves_the_window() {
    let mut before = startable(true);
    before["launches"] = json!(40);
    before["runs"] = Value::Array((10..40).map(|i| {
        json!({"id":format!("run_{i}"),"trigger":"schedule","status":"completed","startedAt":1000+i,"endedAt":1100+i})
    }).collect());
    let bridge = Bridge::with_control(before, true, |_, doc| {
        doc["status"] = json!("idle");
        doc["revision"] = json!(6);
        doc["launches"] = json!(41);
        let runs = doc["runs"].as_array_mut().unwrap();
        runs.remove(0);
        runs.push(json!({"id":"run_40","trigger":"manual","status":"completed","startedAt":2000,"endedAt":2001}));
    })
    .await;
    let request = json!({"requestId":"req-start","expectedRevision":4,"action":"start"});
    let (status, ack) = bridge.send(Method::POST, "/msn_root/control", request).await;
    assert_eq!(status, Status::OK, "{ack}");
    assert_eq!(ack["mission"]["finishSequence"], 41);
}

#[tokio::test]
async fn manual_start_receipt_cannot_follow_a_changed_scheduled_result() {
    let bridge = Bridge::with_control(startable(true), true, |method, doc| {
        settle_start(doc, if method == "document" { "failed" } else { "completed" });
    })
    .await;
    let request = json!({"requestId":"req-start","expectedRevision":4,"action":"start"});
    assert_eq!(bridge.send(Method::POST, "/msn_root/control", request.clone()).await.0, Status::OK);
    let (status, body) = bridge.send(Method::POST, "/msn_root/control", request).await;
    assert_eq!(status, Status::CONFLICT);
    assert_eq!(body["code"], "revision-conflict");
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
async fn running_resume_receipt_cannot_follow_a_replaced_pass() {
    let bridge = Bridge::with_control(paused_pass(false), false, |method, doc| {
        doc["status"] = json!("running");
        doc["revision"] = json!(4);
        if method == "document" {
            doc["runs"][0]["id"] = json!("run_other");
        }
    })
    .await;
    let request = json!({"requestId":"req-start","expectedRevision":3,"action":"start"});
    let (status, ack) = bridge.send(Method::POST, "/msn_root/control", request.clone()).await;
    assert_eq!(status, Status::OK, "{ack}");
    assert_eq!(ack["mission"]["control"]["completedRevision"], 4);
    let (status, body) = bridge.send(Method::POST, "/msn_root/control", request).await;
    assert_eq!(status, Status::CONFLICT);
    assert_eq!(body["code"], "revision-conflict");
}

#[tokio::test]
async fn resume_needs_the_same_pass_and_coordinator_at_a_newer_revision() {
    for (path, value) in [
        ("/revision", json!(5)),
        ("/revision", json!(JS_MAX + 1)),
        ("/sessionID", json!("ses_other")),
        ("/runs", json!([])),
        ("/runs/0/id", json!("run_other")),
        ("/runs/0/startedAt", json!(1800)),
        ("/runs/0/status", json!("running")),
        ("/runs/0/status", json!("stopped")),
        ("/schedules/0/enabled", json!(false)),
        ("/status", json!("paused")),
    ] {
        let bridge = Bridge::with_control(paused_pass(true), false, move |_, doc| {
            finish_pass(doc, "completed");
            *doc.pointer_mut(path).unwrap() = value.clone();
        })
        .await;
        let request = json!({"requestId":"req-start","expectedRevision":5,"action":"start"});
        let (status, body) = bridge.send(Method::POST, "/msn_root/control", request).await;
        assert_eq!(status, Status::BAD_GATEWAY, "{path}: {body}");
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
async fn expired_or_consumed_one_shot_keeps_the_adjacent_cron_available() {
    for (at, tick) in [
        ("2001-01-01T10:00:00Z", None),
        ("2001-01-01T10:00", None),
        ("2001-03-25T02:30", None),
        ("in 15 minutes", Some(1000)),
    ] {
        let mut doc = scheduled();
        let mut once = json!({
            "id":"once", "kind":"mission", "enabled":true, "name":"Once",
            "trigger":{"type":"at", "at":at, "tz":"Europe/Paris"}
        });
        if let Some(tick) = tick {
            once["lastTickAt"] = json!(tick);
            once["lastOutcome"] = json!("failed");
        }
        doc["schedules"].as_array_mut().unwrap().push(once);
        let bridge = Bridge::new(doc).await;
        let (status, body) = bridge.send(Method::GET, "/calendars", Value::Null).await;
        assert_eq!(status, Status::OK, "{at}: {body}");
        let rules = &body["calendars"][0]["rules"];
        assert_eq!(rules[0]["automationID"], "aut_child_0");
        assert_eq!(rules[1]["trigger"]["at"], at);
        assert!(rules[1]["automationID"].is_string());
        assert!(rules[1]["nextDueAt"].is_null());
        assert_eq!(bridge.send(Method::POST, "/calendars/cal_daily/resume", Value::Null).await.0, Status::OK);
    }
}

fn partial_calendar() -> Value {
    let mut doc = startable(true);
    doc["schedules"].as_array_mut().unwrap().push(json!({
        "id":"sch_1", "kind":"mission", "enabled":true, "name":"Later", "lastOutcome":"failed",
        "trigger":{"type":"cron", "cron":"0 10 * * *", "tz":"UTC"}
    }));
    doc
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
async fn partial_calendar_preserves_criteria_and_allows_targeted_pause() {
    let bridge = Bridge::with_inventory(partial_calendar(), vec![calendar_peer()], false, |_, doc| {
        for rule in doc["schedules"].as_array_mut().unwrap() {
            rule.as_object_mut().unwrap().remove("automationID");
        }
    })
    .await;
    let (status, list) = bridge.send(Method::GET, "/calendars", Value::Null).await;
    assert_eq!(status, Status::OK, "{list}");
    assert_eq!(list["calendars"][0]["rules"][0]["automationID"], "aut_good");
    let row = &list["calendars"][1];
    assert_eq!(row["missionID"], "msn_root");
    assert_eq!(row["id"], "cal_daily");
    assert_eq!(row["paused"], false);
    assert_eq!(row["rules"].as_array().unwrap().len(), 1);
    assert_eq!(row["rules"][0]["automationID"], "aut_child_0");
    assert_eq!(row["launch"]["when"][1]["expression"], "0 10 * * *");
    assert_eq!(targeted_calendars(&bridge).await, json!({"calendars":[row]}));
    let stale = json!({"missionID":"msn_root","expectedRevision":3});
    let (status, body) = bridge.send(Method::POST, "/calendars/cal_daily/pause", stale).await;
    assert_eq!(status, Status::CONFLICT);
    assert_eq!(body["code"], "revision-conflict");
    assert!(!bridge.calls.lock().unwrap().iter().any(|(op, _)| op == "control"));
    let condition = json!({"missionID":"msn_root","expectedRevision":4});
    let (status, paused) = bridge.send(Method::POST, "/calendars/cal_daily/pause", condition).await;
    assert_eq!(status, Status::OK, "{paused}");
    assert_eq!(paused["calendars"][0]["paused"], true);
    assert_eq!(paused["calendars"][0]["launch"], row["launch"]);
    assert_eq!(paused["calendars"][0]["rules"][1]["lastOutcome"], "failed");
    assert!(paused["calendars"][0]["rules"][1]["nextDueAt"].is_null());
}

#[tokio::test]
async fn partial_calendar_running_pass_keeps_its_tick_and_graceful_pause_receipt() {
    let mut doc = partial_calendar();
    doc["status"] = json!("running");
    doc["runs"] = json!([{"id":"run_1","trigger":"schedule","startedAt":1200,"status":"running"}]);
    doc["launches"] = json!(1);
    doc["schedules"][0]["lastTickAt"] = json!(1200);
    doc["schedules"][0]["lastOutcome"] = json!("triggered");
    let bridge = Bridge::new(doc).await;
    let target = targeted_calendars(&bridge).await;
    let row = &target["calendars"][0];
    assert_eq!(row["last"]["outcome"], "launched");
    assert_eq!(row["rules"][0]["lastRunAt"], 1200);
    let condition = json!({"missionID":"msn_root","expectedRevision":4});
    assert_eq!(bridge.send(Method::POST, "/calendars/cal_daily/pause", condition).await.0, Status::OK);
    let pause = json!({"requestId":"req-pause","action":"pause","graceful":true,"expectedRevision":4});
    let (status, ack) = bridge.send(Method::POST, "/msn_root/control", pause).await;
    assert_eq!(status, Status::OK, "{ack}");
    assert_eq!(ack["mission"]["control"]["completedRevision"], 5);
    assert_eq!(bridge.calls.lock().unwrap().iter().filter(|(op, _)| op == "control").count(), 1);
}

#[tokio::test]
async fn partial_calendar_creation_does_not_acknowledge_both_triggers() {
    let doc = partial_calendar();
    let request = json!({"configuration":{"objective":"Daily","schedules":doc["schedules"]},"paused":false});
    let bridge = Bridge::new(doc).await;
    for (method, path) in [(Method::POST, "/calendars"), (Method::PUT, "/calendars/cal_new")] {
        let (status, body) = bridge.send(method, path, request.clone()).await;
        assert_eq!(status, Status::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(body["code"], "calendar-unavailable");
    }
}

#[tokio::test]
async fn partial_calendar_cannot_confirm_a_save_or_resume_until_registered() {
    for repaired in [false, true] {
        let mut doc = partial_calendar();
        if repaired {
            doc["schedules"][1]["automationID"] = json!("aut_later");
        }
        let bridge = Bridge::new(doc).await;
        for (method, path, request) in [
            (Method::PUT, "/calendars/cal_daily", json!({"configuration":{"title":"Daily"}})),
            (Method::POST, "/calendars/cal_daily/resume", json!({"missionID":"msn_root","expectedRevision":4})),
            (Method::POST, "/calendars/cal_daily/resume", Value::Null),
        ] {
            let (status, body) = bridge.send(method, path, request).await;
            if repaired {
                assert_eq!(status, Status::OK, "{path}: {body}");
                assert_eq!(body["calendars"][0]["rules"][1]["automationID"], "aut_later");
            } else {
                assert_eq!(status, Status::SERVICE_UNAVAILABLE, "{path}: {body}");
                assert_eq!(body["code"], "calendar-unavailable");
            }
        }
    }
}

#[tokio::test]
async fn partial_calendar_recovered_on_resume_has_two_native_rules() {
    let mut before = partial_calendar();
    before["status"] = json!("paused");
    before["schedules"][0].as_object_mut().unwrap().remove("automationID");
    let bridge = Bridge::with_control(before, false, |_, doc| {
        doc["status"] = json!("idle");
        doc["revision"] = json!(6);
        doc["schedules"][0]["automationID"] = json!("aut_8");
        doc["schedules"][1]["automationID"] = json!("aut_9");
        doc["schedules"][1].as_object_mut().unwrap().remove("lastOutcome");
    })
    .await;
    let condition = json!({"missionID":"msn_root","expectedRevision":4});
    let (status, list) = bridge.send(Method::POST, "/calendars/cal_daily/resume", condition).await;
    assert_eq!(status, Status::OK, "{list}");
    let row = &list["calendars"][0];
    assert_eq!(row["paused"], false);
    assert_eq!(row["rules"][0]["automationID"], "aut_8");
    assert_eq!(row["rules"][1]["automationID"], "aut_9");
    assert_eq!(targeted_calendars(&bridge).await, list);
}

#[tokio::test]
async fn partial_calendar_rejects_ambiguous_identities_and_unexplained_gaps() {
    for (index, key, value) in [
        (0, "automationID", Value::Null),
        (1, "lastOutcome", Value::Null),
        (1, "lastOutcome", json!("waiting")),
        (1, "automationID", json!("")),
        (1, "automationID", json!("aut_child_0")),
    ] {
        let mut doc = partial_calendar();
        doc["schedules"][index][key] = value;
        let (status, body) = Bridge::new(doc).await.send(Method::GET, "/calendars", Value::Null).await;
        assert_eq!(status, Status::SERVICE_UNAVAILABLE, "{key}: {body}");
        assert_eq!(body["code"], "calendar-unavailable");
    }
}

#[tokio::test]
async fn partial_calendar_preserves_rules_when_the_client_cannot_decode_criteria() {
    for (key, value) in [
        ("tz", "Eastern Standard Time"),
        ("tz", "America/New York"),
        ("tz", &"x".repeat(101)),
        ("cron", &"x".repeat(513)),
    ] {
        let mut doc = partial_calendar();
        doc["schedules"][1]["trigger"][key] = json!(value);
        let bridge = Bridge::new(doc).await;
        let (status, list) = bridge.send(Method::GET, "/calendars", Value::Null).await;
        assert_eq!(status, Status::OK, "{list}");
        assert_eq!(targeted_calendars(&bridge).await, list);
        let row = &list["calendars"][0];
        assert_eq!(row["rules"][0]["automationID"], "aut_child_0");
        let failed = &row["rules"][1];
        assert_eq!(failed["trigger"][key], value);
        assert!(row.get("launch").is_none());
        assert_eq!(failed["automationID"], "pending:1");
        assert_eq!(failed["lastOutcome"], "failed");
        assert!(failed.get("nextDueAt").is_none());
        let (status, body) = bridge.send(Method::POST, "/calendars/cal_daily/resume", Value::Null).await;
        assert_eq!(status, Status::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(body["code"], "calendar-unavailable");
        let (status, paused) = bridge.send(Method::POST, "/calendars/cal_daily/pause", Value::Null).await;
        assert_eq!(status, Status::OK, "{paused}");
        assert_eq!(paused["calendars"][0]["rules"][1], *failed);
    }
}

#[tokio::test]
async fn partial_calendar_uses_the_entire_policy_to_decide_whether_to_show_the_failed_rule() {
    for (condition, editable) in [
        (json!({"kind":"github-issue","repository":"org/repo"}), true),
        (json!({"kind":"github-issue","repository":"org/bad repo"}), false),
        (json!({"kind":"branch-commits","ref":"refs/heads/not..valid"}), false),
    ] {
        let mut doc = partial_calendar();
        for rule in doc["schedules"].as_array_mut().unwrap() {
            rule["conditions"] = json!([condition]);
        }
        let bridge = Bridge::new(doc).await;
        let list = targeted_calendars(&bridge).await;
        let row = &list["calendars"][0];
        assert_eq!(row.get("launch").is_some(), editable, "{row}");
        if editable {
            // Creation recovery counts distinct triggers, including any pending rows.
            assert_eq!(row["rules"].as_array().unwrap().len(), 1);
            assert_eq!(row["launch"]["when"][1]["expression"], "0 10 * * *");
        } else {
            assert_eq!(row["rules"][1]["trigger"]["cron"], "0 10 * * *");
            assert_eq!(row["rules"][1]["lastOutcome"], "failed");
        }
    }
}

#[tokio::test]
async fn partial_calendar_retains_uneditable_triggers_before_and_after_pause() {
    let mut doc = partial_calendar();
    doc["schedules"][1]["trigger"] = json!({"type":"every","every":"1 hour"});
    let bridge = Bridge::with_control(doc, false, |_, doc| {
        doc["schedules"][0].as_object_mut().unwrap().remove("automationID");
    })
    .await;
    let list = targeted_calendars(&bridge).await;
    let (status, error) = bridge.send(Method::PUT, "/calendars/cal_daily", json!({"title":"Daily"})).await;
    assert_eq!(status, Status::SERVICE_UNAVAILABLE, "{error}");
    let (status, paused) = bridge.send(Method::POST, "/calendars/cal_daily/pause", Value::Null).await;
    assert_eq!(status, Status::OK, "{paused}");
    for (list, paused) in [(list, false), (paused, true)] {
        let row = &list["calendars"][0];
        assert_eq!(row["paused"], paused);
        assert!(row.get("launch").is_none());
        assert_eq!(row["rules"][0]["trigger"]["cron"], "0 9 * * *");
        let failed = &row["rules"][1];
        assert_eq!(failed["trigger"]["every"], "1 hour");
        assert_eq!(failed["automationID"], "pending:1");
        assert_eq!(failed["lastOutcome"], "failed");
        assert!(failed.get("nextDueAt").is_none());
        assert_eq!(failed["runCount"], 0);
    }
}

#[tokio::test]
async fn partial_calendar_future_registration_is_neither_expired_nor_confirmed() {
    let mut doc = scheduled();
    doc["schedules"].as_array_mut().unwrap().push(json!({
        "id":"once", "kind":"mission", "enabled":true, "name":"Once", "lastOutcome":"failed",
        "trigger":{"type":"at", "at":"2099-01-01T10:00", "tz":"Europe/Paris"}
    }));
    let bridge = Bridge::new(doc.clone()).await;
    let (status, body) = bridge.send(Method::GET, "/calendars", Value::Null).await;
    assert_eq!(status, Status::OK, "{body}");
    let row = &body["calendars"][0];
    assert_eq!(row["rules"].as_array().unwrap().len(), 1);
    assert_eq!(row["rules"][0]["automationID"], "aut_child_0");
    assert_eq!(row["launch"]["when"][1]["at"], "2099-01-01T10:00");
    assert_eq!(targeted_calendars(&bridge).await, body);
    let (status, body) = bridge.send(Method::POST, "/calendars/cal_daily/resume", Value::Null).await;
    assert_eq!(status, Status::SERVICE_UNAVAILABLE);
    assert_eq!(body["code"], "calendar-unavailable");
    assert_eq!(bridge.send(Method::POST, "/calendars/cal_daily/pause", Value::Null).await.0, Status::OK);

    doc["schedules"][1].as_object_mut().unwrap().remove("lastOutcome");
    let (status, body) = Bridge::new(doc).await.send(Method::GET, "/calendars", Value::Null).await;
    assert_eq!(status, Status::SERVICE_UNAVAILABLE);
    assert_eq!(body["code"], "calendar-unavailable");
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
async fn a_resume_that_stays_paused_after_registration_failure_is_not_confirmed() {
    let mut doc = scheduled();
    doc["status"] = json!("paused");
    doc["schedules"][0].as_object_mut().unwrap().remove("automationID");
    doc["schedules"][0]["lastOutcome"] = json!("failed");
    let bridge = Bridge::new(doc).await;
    let (status, body) = bridge.send(Method::POST, "/calendars/cal_daily/resume", Value::Null).await;
    assert!(bridge.calls.lock().unwrap().iter().any(|(op, _)| op == "control"));
    assert!(!status.is_success(), "{body}");
    assert_eq!(body["code"], "calendar-unavailable");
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
