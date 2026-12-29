use crate::*;
use serde_json::{Value, json};

fn call(
    store: &mut Store,
    session: &str,
    tool: &str,
    arguments: Value,
    defaults: &ProfileDefaults,
    now: i64,
) -> Value {
    let action: Action =
        serde_json::from_value(json!({ "tool": tool, "arguments": arguments })).unwrap();
    act_with_defaults(store, session, action, defaults, now).unwrap()
}

fn manual() -> Trigger {
    Trigger {
        kind: "manual".into(),
        cause: None,
    }
}

fn model_ref(provider: &str, id: &str, variant: Option<&str>) -> Model {
    Model {
        provider: provider.into(),
        id: id.into(),
        variant: variant.map(Into::into),
    }
}

fn profiles_with_role(role: &str, model: &str, variant: &str) -> Profiles {
    let mut profiles = Profiles::default();
    profiles.roles.insert(
        role.into(),
        Execution {
            agent: Some("general".into()),
            model: Some(model_ref("p", model, Some(variant))),
        },
    );
    profiles
}

fn find_node<'a>(doc: &'a Value, key: &str) -> &'a Value {
    doc["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["key"] == key)
        .unwrap()
}

/// Orion's witness: A completed, B assigned (`prepared` -> `delivered`), C ready.
/// After editing the root objective and role profile, retiring A and opening round 2:
/// A and B keep their frozen initial assignment/profile and historical brief; only C and A2 update.
#[test]
fn frozen_assignment_and_retired_history_survive_root_edit_and_plan_changes() {
    let mut store = Store::in_memory().unwrap();
    let defaults = ProfileDefaults::default();
    let mission = store
        .create(
            &NewMission {
                title: "Nodal".into(),
                objective: "Initial objective".into(),
                playbook: "debug".into(),
                profiles: profiles_with_role("implementer", "initial", "low"),
                session: Some("ses_coord".into()),
                ..Default::default()
            },
            1,
        )
        .unwrap();
    store.open_pass(&mission.id, &manual(), 2).unwrap();

    call(
        &mut store,
        "ses_coord",
        "plan",
        json!({
            "reason": "Initial plan",
            "set": [
                { "key": "a", "title": "A", "brief": "Brief A", "role": "implementer", "stage": "fix", "round": 1 },
                { "key": "b", "title": "B", "brief": "Brief B", "role": "implementer" },
                { "key": "c", "title": "C", "brief": "Brief C", "role": "implementer" }
            ]
        }),
        &defaults,
        3,
    );

    let a_start = call(
        &mut store,
        "ses_coord",
        "start",
        json!({ "step": "a", "session": "ses_a", "effect": "fx-a" }),
        &defaults,
        4,
    );
    let a_prompt = a_start["assignment"].as_str().unwrap().to_owned();
    assert!(a_prompt.contains("Initial objective"));
    call(
        &mut store,
        "ses_coord",
        "report",
        json!({
            "step": "a",
            "state": "succeeded",
            "verdict": "changes-required",
            "summary": "Found 1005",
            "evidence": ["proof-a"]
        }),
        &defaults,
        5,
    );

    // First start of B has no session yet: assignment is frozen as `prepared`.
    let b_first = call(
        &mut store,
        "ses_coord",
        "start",
        json!({ "step": "b" }),
        &defaults,
        6,
    );
    let b_prompt = b_first["assignment"].as_str().unwrap().to_owned();
    assert!(b_prompt.contains("Initial objective"));
    let doc = document(&store, &store.mission(&mission.id).unwrap(), "/repo").unwrap();
    assert_eq!(find_node(&doc, "b")["assignmentState"], "prepared");

    // Edit root objective and role profile while B is assigned and C is ready.
    store
        .edit(
            &mission.id,
            None,
            &Edit {
                objective: Some("Revised objective".into()),
                profiles: Some(profiles_with_role("implementer", "later", "high")),
                ..Default::default()
            },
            7,
        )
        .unwrap();

    // Attaching session to B returns the frozen initial assignment and profile, and switches state to `delivered`.
    let b_linked = call(
        &mut store,
        "ses_coord",
        "start",
        json!({ "step": "b", "session": "ses_b" }),
        &defaults,
        8,
    );
    assert_eq!(b_linked["already_started"], json!(true));
    assert_eq!(b_linked["assignment"].as_str(), Some(b_prompt.as_str()));
    assert_eq!(b_linked["profile"]["model"]["id"], "initial");

    // Edit upcoming step C directly.
    let current = store.mission(&mission.id).unwrap();
    store
        .edit_step(
            &mission.id,
            Some(current.revision),
            "c",
            &StepEdit {
                title: Some("C edited".into()),
                brief: Some("Brief C edited".into()),
                role: Some("validator".into()),
            },
            9,
        )
        .unwrap();

    // Coordinator retires A and opens round 2 with a reason.
    call(
        &mut store,
        "ses_coord",
        "plan",
        json!({
            "reason": "Round 2 after 1005",
            "retire": ["a"],
            "set": [
                { "key": "a2", "title": "A2", "brief": "Brief A2", "role": "implementer", "stage": "fix", "round": 2 }
            ]
        }),
        &defaults,
        10,
    );

    let doc = document(&store, &store.mission(&mission.id).unwrap(), "/repo").unwrap();
    assert_eq!(doc["planNote"]["reason"], "Round 2 after 1005");

    let node_a = find_node(&doc, "a");
    assert_eq!(node_a["retired"], true);
    assert_eq!(node_a["status"], "completed");
    assert_eq!(node_a["verdict"], "changes-required");
    assert_eq!(node_a["effect"], "fx-a");
    assert_eq!(node_a["assignmentState"], "delivered");
    assert_eq!(node_a["assignment"].as_str(), Some(a_prompt.as_str()));
    assert_eq!(node_a["profileFrozen"], true);
    assert_eq!(node_a["profile"]["model"]["id"], "initial");
    let report_a = doc["reports"]
        .as_array()
        .unwrap()
        .iter()
        .find(|rep| rep["nodeKey"] == "a")
        .unwrap();
    assert_eq!(report_a["brief"], "Brief A");
    assert_eq!(report_a["assignment"].as_str(), Some(a_prompt.as_str()));
    assert_eq!(report_a["verdict"], "changes-required");
    assert_eq!(report_a["effect"], "fx-a");
    assert_eq!(report_a["evidence"], json!(["proof-a"]));

    let node_b = find_node(&doc, "b");
    assert_eq!(node_b["assignmentState"], "delivered");
    assert_eq!(node_b["assignment"].as_str(), Some(b_prompt.as_str()));
    assert_eq!(node_b["profileFrozen"], true);
    assert_eq!(node_b["profile"]["model"]["id"], "initial");

    let node_c = find_node(&doc, "c");
    assert_eq!(node_c["title"], "C edited");
    assert_eq!(node_c["role"], "validator");
    assert_eq!(node_c["assignmentState"], "upcoming");
    let c_prompt = node_c["assignment"].as_str().unwrap();
    assert!(c_prompt.contains("Revised objective"));
    assert!(c_prompt.contains("Brief C edited"));

    let node_a2 = find_node(&doc, "a2");
    assert_eq!(node_a2["assignmentState"], "upcoming");
    assert!(
        node_a2["assignment"]
            .as_str()
            .unwrap()
            .contains("Revised objective")
    );
    assert_eq!(node_a2["profile"]["model"]["id"], "later");

    // A subsequent plan change without a reason leaves `planNote` empty for the new revision.
    call(
        &mut store,
        "ses_coord",
        "plan",
        json!({ "set": [{ "key": "d", "title": "D", "brief": "Brief D", "role": "validator" }] }),
        &defaults,
        11,
    );
    let doc = document(&store, &store.mission(&mission.id).unwrap(), "/repo").unwrap();
    assert!(doc.get("planNote").is_none());
}

#[test]
fn edit_step_guards_and_unrecorded_legacy_attempt() {
    let mut store = Store::in_memory().unwrap();
    let defaults = ProfileDefaults::default();
    let mission = store
        .create(
            &NewMission {
                title: "Guards".into(),
                objective: "Original".into(),
                playbook: "debug".into(),
                session: Some("ses_guard".into()),
                ..Default::default()
            },
            1,
        )
        .unwrap();
    store.open_pass(&mission.id, &manual(), 2).unwrap();
    call(
        &mut store,
        "ses_guard",
        "plan",
        json!({
            "set": [
                { "key": "a", "title": "A", "brief": "B", "role": "implementer" },
                { "key": "b", "title": "B", "brief": "B", "role": "implementer" },
                { "key": "c", "title": "C", "brief": "B", "role": "implementer" },
                { "key": "sub", "title": "Sub", "brief": "Child", "playbook": "custom" }
            ]
        }),
        &defaults,
        3,
    );
    call(
        &mut store,
        "ses_guard",
        "start",
        json!({ "step": "a", "session": "ses_a" }),
        &defaults,
        4,
    );
    call(
        &mut store,
        "ses_guard",
        "report",
        json!({ "step": "a", "state": "succeeded", "summary": "ok" }),
        &defaults,
        5,
    );
    call(
        &mut store,
        "ses_guard",
        "start",
        json!({ "step": "b", "session": "ses_b" }),
        &defaults,
        6,
    );
    call(
        &mut store,
        "ses_guard",
        "plan",
        json!({ "retire": ["c"] }),
        &defaults,
        7,
    );

    let edit = StepEdit {
        brief: Some("Updated".into()),
        ..Default::default()
    };
    assert!(matches!(
        store.edit_step(&mission.id, None, "a", &edit, 8),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        store.edit_step(&mission.id, None, "b", &edit, 8),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        store.edit_step(&mission.id, None, "c", &edit, 8),
        Err(Error::NotFound(_))
    ));
    assert!(matches!(
        store.edit_step(&mission.id, None, "sub", &edit, 8),
        Err(Error::Conflict(_))
    ));

    call(
        &mut store,
        "ses_guard",
        "plan",
        json!({ "set": [{ "key": "d", "title": "D", "brief": "B", "role": "implementer" }] }),
        &defaults,
        9,
    );
    let rev = store.mission(&mission.id).unwrap().revision;
    assert!(matches!(
        store.edit_step(&mission.id, Some(rev - 1), "d", &edit, 10),
        Err(Error::Stale)
    ));
    assert!(matches!(
        store.edit_step(&mission.id, None, "d", &StepEdit::default(), 10),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        store.edit_step(
            &mission.id,
            None,
            "d",
            &StepEdit {
                title: Some("   ".into()),
                ..Default::default()
            },
            10
        ),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        store.edit_step(
            &mission.id,
            None,
            "d",
            &StepEdit {
                role: Some("missing-role".into()),
                ..Default::default()
            },
            10
        ),
        Err(Error::Invalid(_))
    ));

    // Legacy attempt without snapshot row stays `unrecorded` and never fabricates an assignment.
    let doc = document(&store, &store.mission(&mission.id).unwrap(), "/repo").unwrap();
    let att_id: i64 = find_node(&doc, "a")["attemptID"]
        .as_str()
        .unwrap()
        .strip_prefix("att_")
        .unwrap()
        .parse()
        .unwrap();
    store.delete_attempt_assignment_for_test(att_id).unwrap();
    store
        .edit(
            &mission.id,
            None,
            &Edit {
                objective: Some("Later objective".into()),
                ..Default::default()
            },
            11,
        )
        .unwrap();
    let doc = document(&store, &store.mission(&mission.id).unwrap(), "/repo").unwrap();
    let node_a = find_node(&doc, "a");
    assert_eq!(node_a["assignmentState"], "unrecorded");
    assert!(node_a.get("assignment").is_none());
    let report_a = doc["reports"]
        .as_array()
        .unwrap()
        .iter()
        .find(|rep| rep["nodeKey"] == "a")
        .unwrap();
    assert_eq!(report_a["assignmentState"], "unrecorded");
    assert!(report_a.get("assignment").is_none());

    // A repeated `start` on a running legacy attempt must not rebuild assignment or profile either.
    let b_att_id: i64 = find_node(&doc, "b")["attemptID"]
        .as_str()
        .unwrap()
        .strip_prefix("att_")
        .unwrap()
        .parse()
        .unwrap();
    store.delete_attempt_assignment_for_test(b_att_id).unwrap();
    store.delete_attempt_profile_for_test(b_att_id).unwrap();
    store
        .edit(
            &mission.id,
            None,
            &Edit {
                profiles: Some(profiles_with_role("implementer", "later", "high")),
                ..Default::default()
            },
            12,
        )
        .unwrap();
    let b_retry = call(
        &mut store,
        "ses_guard",
        "start",
        json!({ "step": "b", "session": "ses_b_2" }),
        &defaults,
        13,
    );
    assert_eq!(b_retry["already_started"], json!(true));
    assert_eq!(b_retry["assignment_state"], "unrecorded");
    assert!(b_retry.get("assignment").is_none());
    assert_eq!(b_retry["profile_frozen"], json!(false));
    assert!(b_retry.get("profile").is_none());
}

#[test]
fn fresh_pass_key_reincarnation_preserves_each_attempts_historical_brief() {
    let mut store = Store::in_memory().unwrap();
    let defaults = ProfileDefaults::default();
    let mission = store
        .create(
            &NewMission {
                title: "Fresh".into(),
                objective: "Obj".into(),
                playbook: "custom".into(),
                session: Some("ses_fresh".into()),
                ..Default::default()
            },
            1,
        )
        .unwrap();
    store.open_pass(&mission.id, &manual(), 2).unwrap();
    call(
        &mut store,
        "ses_fresh",
        "plan",
        json!({ "set": [{ "key": "x", "title": "X1", "brief": "Old brief", "role": "specialist" }] }),
        &defaults,
        3,
    );
    call(
        &mut store,
        "ses_fresh",
        "start",
        json!({ "step": "x", "session": "ses_x1" }),
        &defaults,
        4,
    );
    call(
        &mut store,
        "ses_fresh",
        "report",
        json!({ "step": "x", "state": "succeeded", "summary": "first" }),
        &defaults,
        5,
    );
    call(
        &mut store,
        "ses_fresh",
        "finish",
        json!({ "outcome": "completed", "summary": "pass 1" }),
        &defaults,
        6,
    );

    // A scheduled pass is fresh and clears completed step `x` before re-adding it under the same key.
    store
        .open_pass(
            &mission.id,
            &Trigger {
                kind: "schedule".into(),
                cause: Some("rule@7".into()),
            },
            7,
        )
        .unwrap();
    call(
        &mut store,
        "ses_fresh",
        "plan",
        json!({ "set": [{ "key": "x", "title": "X2", "brief": "New brief", "role": "specialist" }] }),
        &defaults,
        8,
    );
    call(
        &mut store,
        "ses_fresh",
        "start",
        json!({ "step": "x", "session": "ses_x2" }),
        &defaults,
        9,
    );
    call(
        &mut store,
        "ses_fresh",
        "report",
        json!({ "step": "x", "state": "succeeded", "summary": "second" }),
        &defaults,
        10,
    );
    call(
        &mut store,
        "ses_fresh",
        "plan",
        json!({ "retire": ["x"] }),
        &defaults,
        11,
    );

    let doc = document(&store, &store.mission(&mission.id).unwrap(), "/repo").unwrap();
    let node_x = find_node(&doc, "x");
    assert_eq!(node_x["retired"], true);
    assert_eq!(node_x["brief"], "New brief");
    let reports = doc["reports"].as_array().unwrap();
    let old_report = reports
        .iter()
        .find(|rep| rep["summary"] == "first")
        .unwrap();
    let new_report = reports
        .iter()
        .find(|rep| rep["summary"] == "second")
        .unwrap();
    assert!(old_report["nodeKey"].as_str().unwrap().ends_with(":x"));
    assert_eq!(old_report["brief"], "Old brief");
    assert_eq!(new_report["nodeKey"], "x");
    assert_eq!(new_report["brief"], "New brief");
}

#[test]
fn pending_step_edit_notice_is_idempotent_consumed_once_and_cleared_on_read() {
    let mut store = Store::in_memory().unwrap();
    let defaults = ProfileDefaults::default();
    let mission = store
        .create(
            &NewMission {
                title: "Notice".into(),
                playbook: "custom".into(),
                session: Some("ses_notice".into()),
                ..Default::default()
            },
            1,
        )
        .unwrap();
    let pass = store.open_pass(&mission.id, &manual(), 2).unwrap().unwrap();
    call(
        &mut store,
        "ses_notice",
        "plan",
        json!({ "set": [{ "key": "x", "title": "X", "brief": "B1", "role": "specialist" }] }),
        &defaults,
        3,
    );

    store
        .edit_step(
            &mission.id,
            None,
            "x",
            &StepEdit {
                brief: Some("B2".into()),
                ..Default::default()
            },
            4,
        )
        .unwrap();
    let opening = store
        .prepare_opening(&pass.id, "ses_notice", "open_1", 5)
        .unwrap();
    assert!(!opening.text.contains("updated upcoming steps"));

    store
        .edit_step(
            &mission.id,
            None,
            "x",
            &StepEdit {
                brief: Some("B3".into()),
                ..Default::default()
            },
            6,
        )
        .unwrap();
    let owed = Owed {
        session: "ses_notice",
        stop: "stop_1",
        text: "Continue.",
        failures: 0,
    };
    let turn1 = store.prepare_turn(&pass.id, &owed, 7).unwrap();
    assert!(turn1.text.contains("updated upcoming steps: x"));
    let turn1_again = store.prepare_turn(&pass.id, &owed, 8).unwrap();
    assert_eq!(turn1_again.text, turn1.text);

    let turn2 = store
        .prepare_turn(
            &pass.id,
            &Owed {
                stop: "stop_2",
                ..owed
            },
            9,
        )
        .unwrap();
    assert!(!turn2.text.contains("updated upcoming steps"));

    store
        .edit_step(
            &mission.id,
            None,
            "x",
            &StepEdit {
                brief: Some("B4".into()),
                ..Default::default()
            },
            10,
        )
        .unwrap();
    call(&mut store, "ses_notice", "read", json!({}), &defaults, 11);
    let turn3 = store
        .prepare_turn(
            &pass.id,
            &Owed {
                stop: "stop_3",
                ..owed
            },
            12,
        )
        .unwrap();
    assert!(!turn3.text.contains("updated upcoming steps"));
}
