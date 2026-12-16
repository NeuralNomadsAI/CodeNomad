use super::*;

#[tokio::test]
async fn manual_start_never_claims_an_ambiguous_pause_or_publishes_a_replayable_receipt() {
    // A failed registration during admission can survive both an automatic
    // pause and a user pause after an unavailable inventory at settlement.
    for initial in ["paused", "idle"] {
        for outcome in ["failed", "completed"] {
            let mut before = startable(true);
            before["status"] = json!(initial);
            before["revision"] = json!(2);
            if initial == "paused" {
                before["schedules"][0].as_object_mut().unwrap().remove("automationID");
                before["schedules"][0]["lastOutcome"] = json!("failed");
            }
            let bridge = Bridge::with_control(before, true, move |_, doc| {
                settle_start(doc, outcome);
                doc["revision"] = json!(7);
                doc["status"] = json!("paused");
                doc["schedules"][0].as_object_mut().unwrap().remove("automationID");
                doc["schedules"][0]["lastOutcome"] = json!("failed");
            })
            .await;
            let request = json!({"requestId":"req-race","expectedRevision":2,"action":"start"});
            let (status, ack) = bridge.send(Method::POST, "/msn_root/control", request.clone()).await;
            assert_eq!(status, Status::BAD_GATEWAY, "{initial} {outcome}: {ack}");
            let (status, replay) = bridge.send(Method::POST, "/msn_root/control", request).await;
            assert_eq!(status, Status::CONFLICT);
            assert_eq!(replay["code"], "revision-conflict");
            let (status, page) = bridge
                .send(Method::POST, "/panel-page", json!({"source":"mission","missionID":"msn_root","header":true}))
                .await;
            assert_eq!(status, Status::OK);
            let header: Value = serde_json::from_str(page["page"]["pieces"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(header["root"]["revision"], 7);
            assert_eq!(header["root"]["status"], outcome);
            assert!(header["control"].is_null());
            let calls = bridge.calls.lock().unwrap();
            assert_eq!(calls.iter().filter(|(op, _)| op == "control").count(), 1);
            assert!(!calls.iter().any(|(op, _)| op == "inventory"));
        }
    }
}

#[tokio::test]
async fn active_calendar_without_any_registration_is_readable_and_pausable_but_not_confirmed() {
    let mut running = scheduled();
    running["runs"] = json!([{"id":"run_1","trigger":"manual","startedAt":1200,"status":"running"}]);
    for mut doc in [running, partial_calendar()] {
        doc["schedules"][0].as_object_mut().unwrap().remove("automationID");
        doc["schedules"][0]["lastOutcome"] = json!("failed");
        let schedules = &doc["schedules"];
        let bridge = Bridge::with_inventory(doc.clone(), vec![calendar_peer()], false, |_, _| {}).await;
        let (status, list) = bridge.send(Method::GET, "/calendars", Value::Null).await;
        assert_eq!(status, Status::OK, "{list}");
        assert_eq!(list["calendars"][0]["rules"][0]["automationID"], "aut_good");
        let row = &list["calendars"][1];
        assert_eq!(row["missionID"], "msn_root");
        assert_eq!(row["id"], "cal_daily");
        assert_eq!(row["paused"], false);
        assert_eq!(row["launch"]["when"][0]["expression"], "0 9 * * *");
        for (index, schedule) in schedules.as_array().unwrap().iter().enumerate() {
            let rule = &row["rules"][index];
            assert_eq!(rule["automationID"], format!("pending:{index}"));
            assert_eq!(rule["trigger"], schedule["trigger"]);
            assert_eq!(rule["lastOutcome"], "failed");
            assert!(rule.get("nextDueAt").is_none());
        }
        assert_eq!(targeted_calendars(&bridge).await, json!({"calendars":[row]}));
        let condition = json!({"missionID":"msn_root","expectedRevision":4});
        for (method, path, request) in [
            (Method::POST, "/calendars", json!({"configuration":{"objective":"Daily","schedules":schedules}})),
            (Method::PUT, "/calendars/cal_daily", json!({"title":"Daily"})),
            (Method::POST, "/calendars/cal_daily/resume", condition.clone()),
        ] {
            let (status, body) = bridge.send(method, path, request).await;
            assert_eq!(status, Status::SERVICE_UNAVAILABLE, "{path}: {body}");
            assert_eq!(body["code"], "calendar-unavailable");
        }
        let (status, paused) = bridge.send(Method::POST, "/calendars/cal_daily/pause", condition).await;
        assert_eq!(status, Status::OK, "{paused}");
        assert_eq!(paused["calendars"][0]["paused"], true);
        assert_eq!(paused["calendars"][0]["rules"], row["rules"]);
    }
}

#[tokio::test]
async fn consumed_or_local_row_keeps_a_partial_calendar_readable_and_pausable() {
    for (enabled, registered) in [(true, true), (true, false), (false, false), (false, true)] {
        let mut doc = partial_calendar();
        let first = &mut doc["schedules"][0];
        first["enabled"] = json!(enabled);
        if enabled {
            first["trigger"] = json!({"type":"at","at":"in 10 minutes"});
            first["lastTickAt"] = json!(1500);
            first["lastOutcome"] = json!("fired");
        }
        if !registered {
            first.as_object_mut().unwrap().remove("automationID");
        }
        doc["schedules"][1]["trigger"] = json!({"type":"every","every":""});
        let bridge = Bridge::with_inventory(doc, vec![calendar_peer()], false, |_, doc| {
            doc["schedules"][0].as_object_mut().unwrap().remove("automationID");
        })
        .await;
        let (status, list) = bridge.send(Method::GET, "/calendars", Value::Null).await;
        assert_eq!(status, Status::OK, "{enabled} {registered}: {list}");
        assert_eq!(list["calendars"][0]["rules"][0]["automationID"], "aut_good");
        let row = &list["calendars"][1];
        assert_eq!(row["rules"].as_array().unwrap().len(), 1);
        let rule = &row["rules"][0];
        assert_eq!(rule["automationID"], if registered { "aut_child_0" } else { "pending:0" });
        if enabled {
            assert_eq!(rule["lastRunAt"], 1500);
        }
        assert!(rule.get("nextDueAt").is_none());
        assert_eq!(targeted_calendars(&bridge).await, json!({"calendars":[row]}));
        let (status, body) = bridge.send(Method::PUT, "/calendars/cal_daily", json!({"title":"Daily"})).await;
        assert_eq!(status, Status::SERVICE_UNAVAILABLE, "{body}");
        let condition = json!({"missionID":"msn_root","expectedRevision":4});
        let (status, paused) = bridge.send(Method::POST, "/calendars/cal_daily/pause", condition).await;
        assert_eq!(status, Status::OK, "{paused}");
        assert_eq!(paused["calendars"][0]["paused"], true);
        assert_eq!(paused["calendars"][0]["rules"][0]["automationID"], "pending:0");
    }
}

#[tokio::test]
async fn local_rows_do_not_confirm_a_partial_resume() {
    let mut doc = partial_calendar();
    doc["schedules"][0]["enabled"] = json!(false);
    let bridge = Bridge::new(doc).await;
    let list = targeted_calendars(&bridge).await;
    let rules = &list["calendars"][0]["rules"];
    assert_eq!(rules[0]["automationID"], "aut_child_0");
    assert_eq!(rules[1]["automationID"], "pending:1");
    assert_eq!(rules[1]["lastOutcome"], "failed");
    let (status, body) = bridge.send(Method::POST, "/calendars/cal_daily/resume", Value::Null).await;
    assert_eq!(status, Status::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "calendar-unavailable");
}

fn unattempted_calendar(status: &str) -> Value {
    let mut doc = startable(true);
    doc["status"] = json!(status);
    doc["schedules"][0].as_object_mut().unwrap().remove("automationID");
    doc["schedules"].as_array_mut().unwrap().insert(
        0,
        json!({"id":"new","name":"New","kind":"mission","enabled":true,"trigger":{"type":"every","every":""}}),
    );
    doc
}

#[tokio::test]
async fn unattempted_local_trigger_preserves_the_neighbor_and_original_row_identity() {
    for state in ["paused", "draft"] {
        let bridge = Bridge::with_inventory(unattempted_calendar(state), vec![calendar_peer()], false, |_, _| {}).await;
        let (status, list) = bridge.send(Method::GET, "/calendars", Value::Null).await;
        assert_eq!(status, Status::OK, "{state}: {list}");
        assert_eq!(list["calendars"][0]["rules"][0]["automationID"], "aut_good");
        let row = &list["calendars"][1];
        assert_eq!(row["id"], "cal_daily");
        assert_eq!(row["paused"], state == "paused");
        assert_eq!(row["rules"].as_array().unwrap().len(), 1);
        assert_eq!(row["rules"][0]["automationID"], "pending:1");
        assert_eq!(row["rules"][0]["trigger"]["cron"], "0 9 * * *");
        assert!(row["rules"][0].get("lastOutcome").is_none());
        assert_eq!(targeted_calendars(&bridge).await, json!({"calendars":[row]}));
        let (status, body) = bridge.send(Method::PUT, "/calendars/cal_daily", json!({"title":"Daily"})).await;
        assert_eq!(status, Status::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(body["code"], "calendar-unavailable");
    }
}

#[tokio::test]
async fn unattempted_active_trigger_cannot_be_omitted_as_a_local_row() {
    let mut doc = unattempted_calendar("idle");
    doc["schedules"][1]["automationID"] = json!("aut_good");
    let (status, body) = Bridge::new(doc).await.send(Method::GET, "/calendars", Value::Null).await;
    assert_eq!(status, Status::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "calendar-unavailable");
}

#[tokio::test]
async fn failed_empty_trigger_does_not_hide_the_neighbor_or_block_pause() {
    for trigger in [json!({"type":"every","every":""}), json!({"type":"cron","cron":"","tz":"UTC"})] {
        let mut doc = partial_calendar();
        doc["schedules"][1]["trigger"] = trigger;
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
        let (status, body) = bridge.send(Method::PUT, "/calendars/cal_daily", json!({"title":"Daily"})).await;
        assert_eq!(status, Status::SERVICE_UNAVAILABLE, "{body}");
        let condition = json!({"missionID":"msn_root","expectedRevision":4});
        let (status, paused) = bridge.send(Method::POST, "/calendars/cal_daily/pause", condition).await;
        assert_eq!(status, Status::OK, "{paused}");
        assert_eq!(paused["calendars"][0]["paused"], true);
        assert_eq!(paused["calendars"][0]["rules"].as_array().unwrap().len(), 1);
        assert_eq!(targeted_calendars(&bridge).await, paused);
    }
}

#[tokio::test]
async fn failed_empty_trigger_cannot_confirm_resume_or_mask_duplicate_identity() {
    let mut before = partial_calendar();
    before["schedules"][1]["trigger"] = json!({"type":"every","every":""});
    let mut duplicate = before.clone();
    duplicate["schedules"][1]["automationID"] = json!("aut_child_0");
    let (status, _) = Bridge::new(duplicate).await.send(Method::GET, "/calendars", Value::Null).await;
    assert_eq!(status, Status::SERVICE_UNAVAILABLE);
    before["status"] = json!("paused");
    let bridge = Bridge::with_control(before, false, |_, doc| {
        doc["status"] = json!("idle");
        doc["revision"] = json!(6);
    })
    .await;
    let (status, body) = bridge.send(Method::POST, "/calendars/cal_daily/resume", Value::Null).await;
    assert_eq!(status, Status::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "calendar-unavailable");
    assert_eq!(targeted_calendars(&bridge).await["calendars"][0]["paused"], false);
}

#[tokio::test]
async fn manual_start_keeps_its_receipt_when_a_superseded_one_shot_returns_after_the_deadline() {
    let mut before = startable(true);
    before["launchEndsAt"] = json!(1500);
    before["schedules"].as_array_mut().unwrap().push(json!({
        "id":"once","name":"Once","enabled":true,"kind":"mission","automationID":"aut_once",
        "trigger":{"type":"at","at":"in 10 minutes"},
        "conditions":[{"kind":"branch-commits","ref":"refs/heads/main"}]
    }));
    let bridge = Bridge::with_control(before, true, |_, doc| {
        settle_start(doc, "failed");
        doc["schedules"][1]["lastTickAt"] = json!(1950);
        doc["schedules"][1]["lastOutcome"] = json!("skipped");
    })
    .await;
    let request = json!({"requestId":"req-late","expectedRevision":4,"action":"start"});
    let (status, ack) = bridge.send(Method::POST, "/msn_root/control", request.clone()).await;
    assert_eq!(status, Status::OK, "{ack}");
    assert_eq!(ack["mission"]["status"], "failed");
    assert_eq!(ack["mission"]["control"]["completedRevision"], 11);
    assert_eq!(bridge.send(Method::POST, "/msn_root/control", request).await.1, ack);
    assert_eq!(targeted_calendars(&bridge).await["calendars"][0]["paused"], false);
}
