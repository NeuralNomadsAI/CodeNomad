use super::*;

/// A parent whose plan holds two sub-Missions, both launched, and the ID of each.
fn with_parts(store: &mut Store, trigger: &str) -> (Mission, Pass, [String; 2]) {
    let new = NewMission {
        session: Some("ses_1".into()),
        playbook: "custom".into(),
        ..Default::default()
    };
    let mission = store.create(&new, 1).unwrap();
    let trigger = Trigger {
        kind: trigger.into(),
        cause: None,
    };
    let pass = store.open_pass(&mission.id, &trigger, 2).unwrap().unwrap();
    let part =
        |key: &str| json!({ "key": key, "title": key, "brief": "PART", "playbook": "debug" });
    let set = json!({ "set": [part("a"), part("b")] });
    try_call(store, "ses_1", "plan", set, 3).unwrap();
    for step in ["a", "b"] {
        try_call(store, "ses_1", "start", json!({ "step": step }), 4).unwrap();
    }
    let plan = store.mission(&mission.id).unwrap().plan;
    let steps = store.plan(&mission.id, plan).unwrap();
    let ids = steps.into_iter().filter_map(|step| match step.kind {
        StepKind::Mission { id } => Some(id),
        StepKind::Task { .. } => None,
    });
    let ids: Vec<_> = ids.collect();
    for (id, session) in ids.iter().zip(["ses_a", "ses_b"]) {
        let pass = store.current_pass(id).unwrap().unwrap();
        store.give_session(&pass.id, session).unwrap();
    }
    (mission, pass, ids.try_into().unwrap())
}

fn waits(store: &Store, mission: &str) -> bool {
    let running = store.running().unwrap();
    running
        .iter()
        .find(|run| run.mission == mission)
        .unwrap()
        .waits
}

/// The parent is called back for each result, and not before.
#[test]
fn a_sub_mission_gives_its_result_to_its_parent() {
    let mut store = Store::in_memory().unwrap();
    let (mission, pass, [a, b]) = with_parts(&mut store, "manual");
    let child = store.mission(&a).unwrap();
    assert_eq!(
        (child.objective.as_str(), child.playbook.as_str()),
        ("PART", "debug")
    );
    let turn = |store: &mut Store, stop: &str, now: i64| {
        let turn = store
            .prepare_turn(&pass.id, &owed(stop, "Continue"), now)
            .unwrap();
        store.confirm_turn(&turn.message, now).unwrap();
    };
    turn(&mut store, "s1", 5);
    assert!(waits(&store, &mission.id));
    let seen = idle("s2", false);
    let waiting = Running {
        waits: true,
        ..run(9)
    };
    assert_eq!(next_move(None, &waiting, &seen), Move::Wait);

    let forged = json!({ "step": "a", "state": "succeeded", "summary": "s" });
    assert!(try_call(&mut store, "ses_1", "report", forged, 6).is_err());
    let finish = |outcome: &str| json!({ "outcome": outcome, "summary": "RESULT" });
    try_call(&mut store, "ses_a", "finish", finish("completed"), 7).unwrap();
    assert!(!waits(&store, &mission.id));
    let view = try_call(&mut store, "ses_1", "read", json!({}), 8).unwrap();
    let attempt = &view["steps"][0]["attempt"];
    assert_eq!(
        (&attempt["state"], &attempt["summary"], &attempt["session"]),
        (&json!("succeeded"), &json!("RESULT"), &json!("ses_a"))
    );
    turn(&mut store, "s2", 9);
    assert!(waits(&store, &mission.id));

    // One that stops by itself is news too: the parent may try something else.
    let part = store.current_pass(&b).unwrap().unwrap();
    store
        .pause(&part.id, PauseReason::Failed, None, 10)
        .unwrap();
    assert!(!waits(&store, &mission.id));
    turn(&mut store, "s3", 11);
    assert!(waits(&store, &mission.id));
    let given_up = json!({ "step": "b", "state": "cancelled", "summary": "s" });
    try_call(&mut store, "ses_1", "report", given_up, 12).unwrap();
    assert_eq!(store.mission(&b).unwrap().status, Status::Stopped);
    assert_eq!(
        store.halts().unwrap(),
        [(part.id.clone(), "ses_b".to_owned())]
    );
    store.halted(&part.id).unwrap();
    assert!(store.halts().unwrap().is_empty());
    try_call(&mut store, "ses_1", "finish", finish("completed"), 13).unwrap();
}

#[test]
fn a_mission_takes_its_sub_missions_along() {
    let mut store = Store::in_memory().unwrap();
    let (mission, pass, [a, b]) = with_parts(&mut store, "manual");
    let paused = |store: &Store, id: &str| store.current_pass(id).unwrap().unwrap().paused;
    let part = |store: &Store, id: &str| store.current_pass(id).unwrap().unwrap().id;
    let (pass_a, pass_b) = (part(&store, &a), part(&store, &b));
    store.pause(&pass_b, PauseReason::Failed, None, 5).unwrap();
    store.pause(&pass.id, PauseReason::User, None, 6).unwrap();
    // One that had its own reason to pause keeps it, and does not resume with the parent.
    assert_eq!(
        (paused(&store, &a), paused(&store, &b)),
        (Some(PauseReason::Parent), Some(PauseReason::Failed))
    );
    assert_eq!(
        store.halts().unwrap(),
        [(pass_a.clone(), "ses_a".to_owned())]
    );
    let held = store.held(&pass.id).unwrap();
    assert_eq!(held, [(pass_a.clone(), Some("ses_a".to_owned()))]);
    store.resume(&pass_a, None, 7).unwrap();
    store.resume(&pass.id, None, 7).unwrap();
    assert!(store.halts().unwrap().is_empty());

    store.stop(&mission.id, 8).unwrap();
    for id in [&a, &b] {
        assert_eq!(store.mission(id).unwrap().status, Status::Stopped);
    }
    assert_eq!(store.halts().unwrap().len(), 2);

    // Launched again on its own, it must not be interrupted for the earlier stop. Neither must another Mission once it
    // works in its conversation.
    store.open_pass(&a, &manual(), 9).unwrap().unwrap();
    assert_eq!(store.halts().unwrap().len(), 1);
    let new = NewMission {
        session: Some("ses_b".into()),
        ..Default::default()
    };
    let other = store.create(&new, 10).unwrap();
    let other = store.open_pass(&other.id, &manual(), 10).unwrap().unwrap();
    assert_eq!(store.halts().unwrap().len(), 1);
    store.prepare_opening(&other.id, "ses_b", "s", 11).unwrap();
    assert!(store.halts().unwrap().is_empty());
}

/// What the user paused stays paused, whatever happens to the Missions around it.
#[test]
fn a_resumed_mission_leaves_what_the_user_paused() {
    let mut store = Store::in_memory().unwrap();
    let (_, pass, [a, _]) = with_parts(&mut store, "manual");
    let part =
        json!({ "set": [{ "key": "deep", "title": "D", "brief": "b", "playbook": "debug" }] });
    try_call(&mut store, "ses_a", "plan", part, 5).unwrap();
    try_call(&mut store, "ses_a", "start", json!({ "step": "deep" }), 5).unwrap();
    let pass_a = store.current_pass(&a).unwrap().unwrap().id;
    store.pause(&pass_a, PauseReason::User, None, 6).unwrap();
    store
        .pause(&pass.id, PauseReason::Graceful, None, 7)
        .unwrap();
    // Only the other part comes back with the parent.
    assert_eq!(store.held(&pass.id).unwrap().len(), 1);
    assert_eq!(store.held(&pass_a).unwrap().len(), 1);
    // A pause that cannot wait reaches the parts that were finishing their work.
    let halts = store.halts().unwrap().len();
    store.pause(&pass.id, PauseReason::User, None, 8).unwrap();
    assert_eq!(store.halts().unwrap().len(), halts + 1);
}

/// Without this, the review of yesterday would be done again today, and the plan would grow at each launch.
#[test]
fn a_scheduled_launch_starts_its_sub_missions_over() {
    let mut store = Store::in_memory().unwrap();
    let (mission, pass, [a, b]) = with_parts(&mut store, "schedule");
    let finish = json!({ "outcome": "completed", "summary": "" });
    let step = |key: &str, blocked_by: &[&str]| json!({ "key": key, "title": "T", "role": "r", "brief": "b", "blocked_by": blocked_by });
    let set = json!({ "set": [step("x", &[]), step("later", &["x"]), step("broken", &[]), step("after", &["broken"])] });
    try_call(&mut store, "ses_a", "plan", set, 5).unwrap();
    try_call(&mut store, "ses_a", "start", json!({ "step": "x" }), 6).unwrap();
    let done = json!({ "step": "x", "state": "succeeded", "summary": "s" });
    try_call(&mut store, "ses_a", "report", done, 7).unwrap();
    try_call(&mut store, "ses_a", "start", json!({ "step": "broken" }), 7).unwrap();
    let failed = json!({ "step": "broken", "state": "failed", "summary": "s" });
    try_call(&mut store, "ses_a", "report", failed, 7).unwrap();
    let gave_up = json!({ "outcome": "failed", "summary": "" });
    try_call(&mut store, "ses_a", "finish", gave_up, 8).unwrap();
    for session in ["ses_b", "ses_1"] {
        try_call(&mut store, session, "finish", finish.clone(), 8).unwrap();
    }
    let again = Trigger {
        kind: "schedule".into(),
        cause: None,
    };
    store.open_pass(&mission.id, &again, 9).unwrap().unwrap();
    let start = |store: &mut Store, step: &str, now: i64| {
        try_call(store, "ses_1", "start", json!({ "step": step }), now).unwrap()
    };
    start(&mut store, "a", 10);
    let steps = |store: &mut Store| {
        let view = try_call(store, "ses_a", "read", json!({}), 11).unwrap();
        let steps = view["steps"].as_array().unwrap().iter();
        steps
            .map(|step| (step["key"].clone(), step["state"].clone()))
            .collect::<Vec<_>>()
    };
    // What was done is gone, what was left no longer waits for it. What failed is still to do.
    let left = ["later", "broken", "after"].map(|key| json!(key));
    let states = ["ready", "ready", "waiting"].map(|state| json!(state));
    let expected: Vec<_> = left.into_iter().zip(states).collect();
    assert_eq!(steps(&mut store), expected);
    assert_eq!(store.passes(&b).unwrap().len(), 1);

    // A second attempt in the same launch keeps what the first one did.
    // The same key serves again, for the work of this launch.
    let set = json!({ "set": [step("x", &[])], "retire": ["later", "broken", "after"] });
    try_call(&mut store, "ses_a", "plan", set, 12).unwrap();
    assert_eq!(steps(&mut store), [(json!("x"), json!("ready"))]);
    let start_x = json!({ "step": "x" });
    try_call(&mut store, "ses_a", "start", start_x, 12).unwrap();
    let done = json!({ "step": "x", "state": "succeeded", "summary": "s" });
    try_call(&mut store, "ses_a", "report", done, 13).unwrap();
    let failed = json!({ "outcome": "failed", "summary": "" });
    try_call(&mut store, "ses_a", "finish", failed, 14).unwrap();
    start(&mut store, "a", 15);
    assert_eq!(steps(&mut store), [(json!("x"), json!("succeeded"))]);
    let child = document(&store, &store.mission(&a).unwrap(), "").unwrap();
    let reports = child["reports"].as_array().unwrap();
    assert_eq!(reports.len(), 3);
    assert!(reports[0]["nodeKey"].as_str().unwrap().ends_with(":x"));
    assert_eq!(reports[2]["nodeKey"], "x");
    assert_eq!(pass.number, 1);
}

/// A Mission that only keeps scheduled sub-Missions together never ends. It must stay active without paying for turns.
#[test]
fn a_mission_with_only_scheduled_sub_missions_is_left_alone() {
    let mut store = Store::in_memory().unwrap();
    let (mission, pass) = running(&mut store);
    let child = NewMission {
        parent: Some(mission.id.clone()),
        ..Default::default()
    };
    let child = store.create(&child, 3).unwrap();
    let calendar = |rules: Vec<Rule>| Edit {
        calendar: Some(rules),
        ..Default::default()
    };
    let hourly = calendar(vec![every_hour("hourly")]);
    store.edit(&child.id, None, &hourly, 4).unwrap();
    let turn = |store: &mut Store, now: i64| {
        let stop = format!("s{now}");
        let turn = store
            .prepare_turn(&pass.id, &owed(&stop, "Continue"), now)
            .unwrap();
        store.confirm_turn(&turn.message, now).unwrap();
    };
    let work = |store: &mut Store, step: Step, now: i64| {
        let key = step.key.clone();
        store.change_plan(&mission.id, &[step], &[], now).unwrap();
        key
    };
    assert!(!waits(&store, &mission.id));
    turn(&mut store, 10);
    assert!(waits(&store, &mission.id));

    // New work wakes it, and its result earns one more turn.
    let a = work(&mut store, task("a", &[]), 11);
    assert!(!waits(&store, &mission.id));
    let a = store.start_attempt(&pass.id, &a, None, None, 12).unwrap();
    let done = ended(AttemptState::Succeeded, None);
    store.settle(a.id, &done, 13).unwrap();
    assert!(!waits(&store, &mission.id));
    turn(&mut store, 14);
    assert!(waits(&store, &mission.id));

    // A step that a failure blocks is still the coordinator's to sort out.
    let b = work(&mut store, task("b", &[]), 15);
    work(&mut store, task("c", &["b"]), 15);
    let b = store.start_attempt(&pass.id, &b, None, None, 16).unwrap();
    let failed = ended(AttemptState::Failed, None);
    store.settle(b.id, &failed, 17).unwrap();
    turn(&mut store, 18);
    assert!(!waits(&store, &mission.id));
}

#[test]
fn a_mission_joins_and_leaves_a_plan() {
    let mut store = Store::in_memory().unwrap();
    let (mission, _, [a, _]) = with_parts(&mut store, "manual");
    let other = store.create(&NewMission::default(), 5).unwrap();
    let to = |parent: Option<&str>| Edit {
        parent: Some(parent.map(str::to_owned)),
        ..Default::default()
    };
    store
        .edit(&other.id, None, &to(Some(&mission.id)), 6)
        .unwrap();
    let plan = |store: &Store| {
        let revision = store.mission(&mission.id).unwrap().plan;
        store.plan(&mission.id, revision).unwrap()
    };
    assert_eq!(keys(&plan(&store)), ["a", "b", other.id.as_str()]);
    assert_eq!(store.root(&other.id).unwrap(), mission.id);
    // A circle would have no root, and no view could show it.
    assert!(store.edit(&mission.id, None, &to(Some(&a)), 7).is_err());
    assert_eq!(store.mission(&mission.id).unwrap().parent, None);

    let after = json!({ "set": [{ "key": "c", "title": "C", "role": "r", "brief": "b", "blocked_by": [other.id] }] });
    try_call(&mut store, "ses_1", "plan", after, 8).unwrap();
    // One with its own calendar keeps nobody waiting.
    let calendar = |rules: Vec<Rule>| Edit {
        calendar: Some(rules),
        ..Default::default()
    };
    store
        .edit(&other.id, None, &calendar(vec![every_hour("hourly")]), 8)
        .unwrap();
    let view = try_call(&mut store, "ses_1", "read", json!({}), 8).unwrap();
    assert_eq!(view["steps"][2]["state"], "scheduled");
    assert!(waits(&store, &mission.id));
    assert!(try_call(&mut store, "ses_1", "start", json!({ "step": other.id }), 8).is_err());
    store.edit(&other.id, None, &calendar(vec![]), 8).unwrap();

    store.edit(&other.id, None, &to(None), 9).unwrap();
    assert_eq!(keys(&plan(&store)), ["a", "b", "c"]);
    assert!(plan(&store)[2].blocked_by.is_empty());
    let back = to(Some(&mission.id));
    store.edit(&other.id, None, &back, 9).unwrap();
    assert_eq!(plan(&store).len(), 4);
    store.edit(&other.id, None, &to(None), 9).unwrap();

    // Deleting one that runs gives its parent an answer.
    let removed = store.remove(&a, 10).unwrap();
    assert!(removed[0].mission.id == a && !removed[0].made);
    assert_eq!(keys(&plan(&store)), ["b", "c"]);
    assert_eq!(store.remove(&mission.id, 11).unwrap().len(), 2);
}

/// The user can give several Missions to one conversation: they take turns there, and none stops the work of another.
#[test]
fn missions_take_turns_in_one_conversation() {
    let mut store = Store::in_memory().unwrap();
    let new = NewMission {
        session: Some("ses_1".into()),
        ..Default::default()
    };
    let mut launch = |store: &mut Store, at: i64| {
        let mission = store.create(&new, at).unwrap().id;
        let pass = store
            .open_pass(&mission, &manual(), at)
            .unwrap()
            .unwrap()
            .id;
        (mission, pass)
    };
    let (first, one) = launch(&mut store, 1);
    let (second, two) = launch(&mut store, 2);
    let turn = |store: &Store| {
        let mut running = store.running().unwrap();
        running.retain(|run| run.session.as_deref() == Some("ses_1"));
        assert_eq!(running.len(), 1);
        running.remove(0)
    };
    let agent = |store: &Store| store.coordinated("ses_1").unwrap().0.id;
    assert_eq!(turn(&store).mission, first);
    let opening = store.prepare_opening(&one, "ses_1", "s1", 3).unwrap();
    store.confirm_turn(&opening.message, 3).unwrap();
    assert!(store.at_work(&one).unwrap());
    assert!(
        !store.at_work(&two).unwrap(),
        "Pausing the one that waits leaves the other at work"
    );

    // The agent still finishes what it does for the first one when the second gets its turn.
    store.pause(&one, PauseReason::User, None, 4).unwrap();
    assert_eq!(turn(&store).mission, second);
    assert_eq!(agent(&store), first);
    let opening = store.prepare_opening(&two, "ses_1", "s2", 5).unwrap();
    store.confirm_turn(&opening.message, 5).unwrap();
    assert_eq!(agent(&store), second);
    // Resumed in the middle of the work of another, it waits in its turn, and that work stays the one to interrupt.
    store.resume(&one, Some(&owed("s2", "Go")), 6).unwrap();
    assert_eq!(turn(&store).mission, second);
    assert!(store.at_work(&two).unwrap() && !store.at_work(&one).unwrap());
    let finish = json!({ "outcome": "completed", "summary": "TWO" });
    try_call(&mut store, "ses_1", "finish", finish.clone(), 7).unwrap();
    assert_eq!(store.mission(&second).unwrap().status, Status::Completed);
    // Repeating the call, for a lost answer, does not end the next one.
    assert!(try_call(&mut store, "ses_1", "finish", finish, 7).is_err());
    let next = turn(&store);
    assert_eq!((&next.mission, next.own), (&first, false));
    let mut seen = idle("s3", false);
    seen.stop.as_mut().unwrap().ending = Ending::Interrupted;
    seen.stop_again = seen.stop.clone();
    assert_eq!(next_move(None, &next, &seen), Move::Continue);
    assert_eq!(
        next_move(None, &Running { own: true, ..next }, &seen),
        Move::Pause(PauseReason::Interrupted)
    );
    store.prepare_turn(&one, &owed("s3", "Go"), 8).unwrap();
    assert_eq!(agent(&store), first);

    // While a Mission only waits for its part, another works there, and keeps the conversation when the part ends.
    let part = json!({ "set": [{ "key": "p", "title": "P", "brief": "P", "playbook": "debug" }] });
    try_call(&mut store, "ses_1", "plan", part, 9).unwrap();
    try_call(&mut store, "ses_1", "start", json!({ "step": "p" }), 9).unwrap();
    store.prepare_turn(&one, &owed("s4", "Go"), 10).unwrap();
    let (third, three) = launch(&mut store, 11);
    assert_eq!(turn(&store).mission, third);
    store.prepare_opening(&three, "ses_1", "s5", 12).unwrap();
    let part = store.running().unwrap().into_iter();
    let part = part
        .map(|run| run.pass)
        .find(|pass| *pass != three)
        .unwrap();
    store
        .close_pass(&part, PassOutcome::Completed, "", Status::Completed, 13)
        .unwrap();
    assert_eq!(turn(&store).mission, third);
    store.stop(&third, 14).unwrap();
    assert_eq!(turn(&store).mission, first);
    let removed = store.remove(&second, 9).unwrap();
    assert!(!removed[0].at_work);
}

#[test]
fn pause_and_stop_record_halt_for_recovery_when_requested() {
    let mut store = Store::in_memory().unwrap();
    let new = NewMission {
        session: Some("ses_1".into()),
        ..Default::default()
    };
    let mission = store.create(&new, 1).unwrap().id;
    let pass = store.open_pass(&mission, &manual(), 2).unwrap().unwrap().id;

    // A graceful pause or an immediate pause without halt never asks to interrupt.
    store
        .pause_and_halt(&pass, PauseReason::Graceful, true, 3)
        .unwrap();
    assert!(store.halts().unwrap().is_empty());
    store.resume(&pass, None, 4).unwrap();
    store
        .pause_and_halt(&pass, PauseReason::User, false, 5)
        .unwrap();
    assert!(store.halts().unwrap().is_empty());

    // Escalating a graceful pause to an immediate pause marks halt; a repeat pause keeps it; resuming clears it.
    store.resume(&pass, None, 6).unwrap();
    store
        .pause_and_halt(&pass, PauseReason::Graceful, true, 7)
        .unwrap();
    store
        .pause_and_halt(&pass, PauseReason::User, true, 8)
        .unwrap();
    store
        .pause_and_halt(&pass, PauseReason::User, false, 8)
        .unwrap();
    assert_eq!(store.halts().unwrap(), [(pass.clone(), "ses_1".to_owned())]);
    store.resume(&pass, None, 9).unwrap();
    assert!(store.halts().unwrap().is_empty());

    // Stopping with halt marks the pass; halted clears it without changing revision.
    store.stop_and_halt(&mission, true, 10).unwrap();
    assert_eq!(store.halts().unwrap(), [(pass.clone(), "ses_1".to_owned())]);
    let revision = store.mission(&mission).unwrap().revision;
    store.halted(&pass).unwrap();
    assert_eq!(store.mission(&mission).unwrap().revision, revision);
    assert!(store.halts().unwrap().is_empty());
    // Stopping without an open pass leaves halts empty.
    store.stop_and_halt(&mission, true, 10).unwrap();
    assert!(store.halts().unwrap().is_empty());

    // On a shared conversation, pausing or stopping the waiting Mission (even with an unsent turn) leaves the active one untouched.
    let first = store.create(&new, 11).unwrap().id;
    let one = store.open_pass(&first, &manual(), 11).unwrap().unwrap().id;
    let second = store.create(&new, 12).unwrap().id;
    let two = store.open_pass(&second, &manual(), 12).unwrap().unwrap().id;
    let opening = store.prepare_opening(&one, "ses_1", "s1", 13).unwrap();
    store.confirm_turn(&opening.message, 13).unwrap();
    store
        .pause_and_halt(&two, PauseReason::User, true, 13)
        .unwrap();
    assert!(store.halts().unwrap().is_empty());
    store.resume(&two, None, 13).unwrap();
    store.prepare_opening(&two, "ses_1", "s2", 14).unwrap();
    store.stop_and_halt(&second, true, 15).unwrap();
    assert!(!store.at_work(&two).unwrap());
    assert!(store.halts().unwrap().is_empty());
}
