use super::*;

fn doc(id: &str, status: &str, more: serde_json::Value) -> serde_json::Value {
    let mut doc = json!({ "version": 3, "id": id, "projectID": "p", "projectCanonical": "/project", "parentID": null,
        "rootID": id, "title": id, "objective": "O", "template": "debug", "status": status, "autoReport": false,
        "nodes": [], "schedules": [], "runs": [], "reports": [], "revision": 7, "createdAt": 5, "updatedAt": 30 });
    doc.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    doc
}

/// An old document of one project must not hold the Missions of the others.
#[test]
fn one_bad_document_does_not_hold_the_others() {
    let rows = [
        // The original of a Mission the plugin copied to its project.
        doc(
            "msn_a",
            "idle",
            json!({ "projectID": "global", "updatedAt": 99 }),
        ),
        doc("msn_a", "paused", json!({})),
        doc("msn_b", "idle", json!({ "projectID": "global" })),
        json!({ "version": 3, "id": "msn_b", "nodes": [] }),
        json!({ "cursor": 1 }),
        doc("msn_c", "completed", json!({})),
    ];
    let mut rows: Vec<String> = rows.iter().map(ToString::to_string).collect();
    rows.push("{".into());
    let (documents, left) = Store::readable(&rows).unwrap();
    assert_eq!(left.len(), 2, "{left:?}");
    let mut store = Store::in_memory().unwrap();
    assert_eq!(
        store
            .take_over(&documents, &Default::default(), 100)
            .unwrap(),
        2
    );
    let kept = store.mission("msn_a").unwrap();
    assert_eq!((kept.project.as_str(), kept.updated), ("p", 30));
}

/// The plugin pauses a Mission with its parts: they must also resume together.
#[test]
fn parts_paused_with_their_mission_resume_with_it() {
    let run = |id: &str, status: &str| json!([{ "id": id, "trigger": "manual", "status": status, "startedAt": 20 }]);
    let node = |child: &str| {
        json!({ "key": child, "title": "P", "brief": "B", "status": "running", "blockedBy": [],
            "childMissionID": child, "createdAt": 10, "updatedAt": 25 })
    };
    let documents = [
        doc(
            "msn_top",
            "paused",
            json!({ "runs": run("run_1", "running"), "nodes": [node("msn_part")] }),
        ),
        doc(
            "msn_part",
            "paused",
            json!({ "runs": run("run_2", "running"), "parentID": "msn_top" }),
        ),
    ];
    let mut store = Store::in_memory().unwrap();
    store
        .take_over(&documents, &Default::default(), 100)
        .unwrap();
    assert_eq!(store.held("run_1").unwrap(), [("run_2".to_owned(), None)]);
}

/// Without its limit, a Mission set for ten launches would run forever.
#[test]
fn a_mission_with_a_limit_waits_for_the_user() {
    let run =
        |id: &str| json!([{ "id": id, "trigger": "manual", "status": "running", "startedAt": 20 }]);
    let documents = [
        doc(
            "msn_top",
            "paused",
            json!({ "runs": run("run_1"), "notes": "MINE", "autonomy": { "tokenBudget": 5000 },
                "nodes": [{ "key": "part", "title": "P", "brief": "B", "status": "running", "blockedBy": [],
                    "childMissionID": "msn_part", "createdAt": 10, "updatedAt": 25 }] }),
        ),
        doc(
            "msn_part",
            "paused",
            json!({ "runs": run("run_2"), "parentID": "msn_top" }),
        ),
        doc(
            "msn_daily",
            "paused",
            json!({ "launchLimit": 10, "launches": 3, "launchEndsAt": 1_800_000_000_000_i64,
                "schedules": [{ "id": "s", "name": "D", "kind": "mission", "enabled": true,
                    "trigger": { "type": "every", "every": "1 hour" } }] }),
        ),
    ];
    let live = ["msn_top", "msn_part", "msn_daily"]
        .map(str::to_owned)
        .into();
    let mut store = Store::in_memory().unwrap();
    store.take_over(&documents, &live, 100).unwrap();
    for id in ["msn_top", "msn_part", "msn_daily"] {
        assert_eq!(store.mission(id).unwrap().status, Status::Paused, "{id}");
    }
    let notes = |id: &str| store.mission(id).unwrap().notes;
    assert!(notes("msn_top").contains("5000 tokens per launch"));
    assert!(notes("msn_top").ends_with("MINE"));
    assert!(
        notes("msn_daily").contains("10 launches, 3 done; no launch after 2027-01-15T08:00:00Z")
    );
    assert_eq!(notes("msn_part"), "");
    // Its part goes on with it.
    assert_eq!(store.held("run_1").unwrap(), [("run_2".to_owned(), None)]);
}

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

    assert_eq!(store.take_over(&documents, &live, 104).unwrap(), 0);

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
    // One that waited for the Mission to be free was already marked, and has not happened.
    let mut waits = once.clone();
    waits["deferredTicks"] = json!([{ "scheduleID": "sch_1", "runID": "run_x" }]);
    let mut store = Store::in_memory().unwrap();
    store.take_over(&[waits], &live, 100).unwrap();
    assert_eq!(store.due(100).unwrap()[0].1.due, Some(20));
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

#[test]
fn takeover_normalizes_missing_or_unknown_template_and_allows_legacy_child_edits() {
    let removed = doc(
        "msn_removed",
        "idle",
        json!({
            "template": "removed_playbook",
            "profiles": {
                "coordinator": { "agent": "coord" },
                "roles": {
                    "specialist": { "agent": "spec" },
                    "removed_role": { "agent": "old" }
                }
            }
        }),
    );
    let mut missing = doc("msn_missing", "idle", json!({}));
    missing.as_object_mut().unwrap().remove("template");
    let null_template = doc("msn_null", "idle", json!({ "template": null }));
    let empty = doc(
        "msn_empty",
        "idle",
        json!({
            "template": "",
            "profiles": {
                "coordinator": { "agent": "coord" },
                "roles": {
                    "specialist": { "agent": "spec" },
                    "removed_role": { "agent": "old" }
                }
            }
        }),
    );

    let mut store = Store::in_memory().unwrap();
    store
        .take_over(
            &[removed, missing, null_template, empty],
            &Default::default(),
            100,
        )
        .unwrap();

    let kept = store.mission("msn_removed").unwrap();
    assert_eq!(kept.playbook, "removed_playbook");
    assert_eq!(kept.profiles.coordinator.agent.as_deref(), Some("coord"));
    assert_eq!(
        kept.profiles
            .roles
            .get("specialist")
            .and_then(|e| e.agent.as_deref()),
        Some("spec")
    );
    assert_eq!(
        kept.profiles
            .roles
            .get("removed_role")
            .and_then(|e| e.agent.as_deref()),
        Some("old")
    );
    let guide = instructions(&kept);
    assert!(guide.contains("Session Mesh"), "{guide}");
    assert!(guide.contains("specialist"), "{guide}");
    let task = Step {
        key: "k".into(),
        title: "Work".into(),
        blocked_by: vec![],
        stage: None,
        round: 1,
        kind: StepKind::Task {
            role: "removed_role".into(),
            brief: "Do it".into(),
        },
    };
    let prompt = crate::playbook::assignment(&kept, &task).unwrap();
    assert!(prompt.contains("Session Mesh"), "{prompt}");
    assert!(prompt.contains("as removed_role"), "{prompt}");
    assert!(prompt.contains("Stay within scope."), "{prompt}");
    assert_eq!(
        role_execution(&kept, "removed_role").agent.as_deref(),
        Some("old")
    );

    assert_eq!(store.mission("msn_missing").unwrap().playbook, "custom");
    assert_eq!(store.mission("msn_null").unwrap().playbook, "custom");
    let normalized_empty = store.mission("msn_empty").unwrap();
    assert_eq!(normalized_empty.playbook, "custom");
    assert_eq!(
        normalized_empty.profiles.coordinator.agent.as_deref(),
        Some("coord")
    );
    assert_eq!(
        normalized_empty
            .profiles
            .roles
            .get("specialist")
            .and_then(|e| e.agent.as_deref()),
        Some("spec")
    );
    assert!(!normalized_empty.profiles.roles.contains_key("removed_role"));

    let parent = store
        .create(
            &NewMission {
                title: "Parent".into(),
                playbook: "custom".into(),
                ..Default::default()
            },
            10,
        )
        .unwrap();
    let child = store
        .create(
            &NewMission {
                parent: Some(parent.id.clone()),
                title: "Child".into(),
                playbook: "removed_playbook".into(),
                profiles: Profiles {
                    coordinator: Execution {
                        agent: Some("coord".into()),
                        ..Default::default()
                    },
                    roles: [(
                        "removed_role".into(),
                        Execution {
                            agent: Some("old".into()),
                            ..Default::default()
                        },
                    )]
                    .into(),
                },
                ..Default::default()
            },
            11,
        )
        .unwrap();
    let step = Step {
        key: child.id.clone(),
        title: "Child renamed".into(),
        blocked_by: vec![],
        stage: None,
        round: 1,
        kind: StepKind::Mission {
            id: child.id.clone(),
        },
    };
    let defaults = ProfileDefaults::default();

    store
        .change_parts_with_defaults(
            &parent.id,
            vec![(
                step.clone(),
                Some(Edit {
                    title: Some("Child renamed".into()),
                    objective: Some("Updated objective".into()),
                    ..Default::default()
                }),
                None,
            )],
            &[],
            None,
            &defaults,
            12,
        )
        .unwrap();
    let renamed = store.mission(&child.id).unwrap();
    assert_eq!(renamed.playbook, "removed_playbook");
    assert_eq!(renamed.title, "Child renamed");
    assert_eq!(renamed.objective, "Updated objective");
    assert_eq!(
        renamed
            .profiles
            .roles
            .get("removed_role")
            .and_then(|e| e.agent.as_deref()),
        Some("old")
    );

    store
        .change_parts_with_defaults(
            &parent.id,
            vec![(
                step.clone(),
                Some(Edit::default()),
                Some(json!({ "coordinator": { "agent": "build" } })),
            )],
            &[],
            None,
            &defaults,
            13,
        )
        .unwrap();
    let coord_updated = store.mission(&child.id).unwrap();
    assert_eq!(coord_updated.playbook, "removed_playbook");
    assert_eq!(
        coord_updated.profiles.coordinator.agent.as_deref(),
        Some("build")
    );
    assert_eq!(
        coord_updated
            .profiles
            .roles
            .get("removed_role")
            .and_then(|e| e.agent.as_deref()),
        Some("old")
    );

    store
        .change_parts_with_defaults(
            &parent.id,
            vec![(
                step.clone(),
                Some(Edit::default()),
                Some(json!({ "roles": { "specialist": { "agent": "spec" } } })),
            )],
            &[],
            None,
            &defaults,
            14,
        )
        .unwrap();
    let normalized = store.mission(&child.id).unwrap();
    assert_eq!(normalized.playbook, "custom");
    assert_eq!(
        normalized
            .profiles
            .roles
            .get("specialist")
            .and_then(|e| e.agent.as_deref()),
        Some("spec")
    );
    assert!(!normalized.profiles.roles.contains_key("removed_role"));

    let err = store
        .change_parts_with_defaults(
            &parent.id,
            vec![(
                step,
                Some(Edit {
                    playbook: Some("nonexistent".into()),
                    ..Default::default()
                }),
                None,
            )],
            &[],
            None,
            &defaults,
            15,
        )
        .unwrap_err();
    assert!(matches!(err, Error::Invalid(_)), "{err:?}");
}
