use super::*;

/// The Missions of the plugin must look the same once this engine runs them, and none may start by itself twice.
#[test]
fn the_missions_of_the_plugin_are_taken_over() {
    let node = |key: &str, status: &str, more: serde_json::Value| {
        let mut node = json!({ "id": key, "key": key, "kind": "task", "title": key, "brief": "B", "role": "implementer",
            "status": status, "blockedBy": [], "createdAt": 10, "updatedAt": 25 });
        node.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        node
    };
    let doc = |id: &str, status: &str, more: serde_json::Value| {
        let mut doc = json!({ "version": 3, "id": id, "projectID": "p", "projectCanonical": "/project", "parentID": null,
            "rootID": id, "title": id, "objective": "O", "template": "debug", "status": status, "autoReport": false,
            "nodes": [], "schedules": [], "runs": [], "reports": [], "revision": 7, "createdAt": 5, "updatedAt": 30 });
        doc.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        doc
    };
    let run = |id: &str, status: &str, started: i64| {
        let mut run =
            json!({ "id": id, "trigger": "manual", "status": status, "startedAt": started });
        if status != "running" {
            run["endedAt"] = json!(started + 5);
            run["summary"] = json!("DONE");
        }
        run
    };
    let mission = |key: &str, status: &str, child: &str| {
        node(
            key,
            status,
            json!({ "kind": "mission", "childMissionID": child }),
        )
    };
    let child = doc(
        "msn_child",
        "paused",
        json!({ "parentID": "msn_top", "sessionID": "ses_c", "runs": [run("run_c", "running", 22)] }),
    );
    let mut daily_run = run("run_d", "completed", 20);
    daily_run["trigger"] = json!("schedule");
    daily_run["scheduleID"] = json!("sch_1");
    let documents = [
        // A sub-Mission can come first.
        child,
        doc(
            "msn_top",
            "paused",
            json!({
                "sessionID": "ses_1", "launches": 12, "summary": "SO FAR", "runs": [run("run_1", "completed", 10), run("run_2", "running", 20)],
                "nodes": [
                    node("fix", "completed", json!({ "summary": "FIXED", "sessionID": "ses_f" })),
                    node("test", "running", json!({ "blockedBy": ["fix"], "sessionID": "ses_t" })),
                    node("ask", "blocked", json!({})),
                    node("ship", "pending", json!({ "blockedBy": ["test"] })),
                    mission("part", "running", "msn_child"),
                    mission("daily", "running", "msn_daily"),
                ],
                "reports": [{ "id": "r", "nodeKey": "fix", "sessionID": "ses_f", "outcome": "completed", "summary": "FIXED",
                    "evidence": ["commit"], "next": [], "createdAt": 25 }],
            }),
        ),
        doc(
            "msn_daily",
            "paused",
            json!({
                "parentID": "msn_top", "launches": 1, "runs": [daily_run],
                "schedules": [{ "id": "sch_1", "name": "D", "kind": "mission", "enabled": true, "automationID": "aut_old",
                    "trigger": { "type": "cron", "cron": "0 4 * * *", "tz": "Europe/Paris" }, "lastTickAt": 20, "lastOutcome": "fired", "lastRunID": "run_d" }],
            }),
        ),
        doc(
            "msn_old",
            "completed",
            json!({ "summary": "END", "nodes": [node("a", "completed", json!({}))] }),
        ),
    ];
    let mut store = Store::in_memory().unwrap();
    let live = ["msn_top".to_owned(), "msn_daily".to_owned()].into();
    assert_eq!(store.take_over(&documents, &live, 100).unwrap(), 4);
    let read =
        |store: &Store, id: &str| document(store, &store.mission(id).unwrap(), "/project").unwrap();
    let states = |read: &serde_json::Value| -> Vec<String> {
        let nodes = read["nodes"].as_array().unwrap().iter();
        nodes
            .map(|node| node["status"].as_str().unwrap().to_owned())
            .collect()
    };
    let top = read(&store, "msn_top");
    assert_eq!(
        (&top["status"], &top["launches"], &top["summary"]),
        (&json!("running"), &json!(12), &json!("SO FAR"))
    );
    // The part with its own calendar is ready, not at work.
    assert_eq!(
        states(&top),
        [
            "completed",
            "running",
            "blocked",
            "pending",
            "running",
            "ready"
        ]
    );
    assert_eq!(
        (&top["nodes"][0]["summary"], &top["nodes"][1]["sessionID"]),
        (&json!("FIXED"), &json!("ses_t"))
    );
    assert_eq!(top["reports"][0]["evidence"], json!(["commit"]));
    let daily = read(&store, "msn_daily");
    assert_eq!(
        (&daily["status"], &daily["rootID"]),
        (&json!("idle"), &json!("msn_top"))
    );
    assert_eq!(
        (
            &daily["runs"][0]["scheduleID"],
            &daily["schedules"][0]["lastRunID"]
        ),
        (&json!("sch_1"), &json!("run_d"))
    );
    assert!(store.calendar("msn_daily").unwrap()[0].due.unwrap() > 100);
    let old = read(&store, "msn_old");
    assert_eq!(
        (&old["status"], &old["summary"], states(&old)),
        (
            &json!("completed"),
            &json!("END"),
            vec!["completed".to_owned()]
        )
    );
    // The user had paused the part: it stays so.
    assert_eq!(store.running().unwrap().len(), 1);
    assert_eq!(read(&store, "msn_child")["status"], "paused");

    // The agent gets an opening with its new tools, and its part still answers it.
    store.resume("run_c", None, 101).unwrap();
    let opening = store
        .prepare_opening("run_2", "ses_1", "stop", 102)
        .unwrap();
    assert!(opening.text.contains("your Mission tools changed"));
    let finish = json!({ "outcome": "completed", "summary": "PART" });
    try_call(&mut store, "ses_c", "finish", finish, 103).unwrap();
    assert_eq!(read(&store, "msn_top")["nodes"][4]["summary"], "PART");

    assert!(store.take_over(&documents, &live, 104).is_err());

    // Switched off with the plugin: nothing starts by itself.
    let mut off = documents[2].clone();
    off["parentID"] = json!(null);
    off["status"] = json!("idle");
    let mut store = Store::in_memory().unwrap();
    store.take_over(&[off], &Default::default(), 100).unwrap();
    assert_eq!(read(&store, "msn_daily")["status"], "paused");

    // A single launch missed meanwhile still happens, once.
    let mut once = documents[2].clone();
    once["parentID"] = json!(null);
    once["schedules"][0]["trigger"] = json!({ "type": "at", "at": "1970-01-01T00:00:00.050Z" });
    let live = ["msn_daily".to_owned()].into();
    let mut store = Store::in_memory().unwrap();
    store.take_over(&[once.clone()], &live, 100).unwrap();
    assert!(store.due(100).unwrap().is_empty());
    once["schedules"][0]
        .as_object_mut()
        .unwrap()
        .remove("lastTickAt");
    let mut store = Store::in_memory().unwrap();
    store.take_over(&[once.clone()], &live, 100).unwrap();
    assert_eq!(store.due(100).unwrap()[0].1.due, Some(50));

    // One date that cannot be read does not hold the others.
    once["schedules"][0]["trigger"] =
        json!({ "type": "cron", "cron": "0 4 * * *", "tz": "Nowhere/Here" });
    let mut store = Store::in_memory().unwrap();
    store.take_over(&[once], &live, 100).unwrap();
    assert_eq!(read(&store, "msn_daily")["schedules"][0]["enabled"], false);
}
