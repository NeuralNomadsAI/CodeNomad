use crate::*;
use serde_json::json;

fn task(key: &str, blocked_by: &[&str]) -> Step {
    Step {
        key: key.into(),
        title: key.to_uppercase(),
        blocked_by: blocked_by.iter().map(|k| k.to_string()).collect(),
        stage: None,
        round: 1,
        kind: StepKind::Task {
            role: "implementer".into(),
            brief: format!("Do {key}"),
        },
    }
}

fn manual() -> Trigger {
    Trigger {
        kind: "manual".into(),
        cause: None,
    }
}

fn ended(state: AttemptState, verdict: Option<&str>) -> Settlement {
    Settlement {
        state,
        verdict: verdict.map(Into::into),
        summary: "done".into(),
        evidence: json!(["log"]),
        artifact: None,
    }
}

fn running(store: &mut Store) -> (Mission, Pass) {
    let mission = store
        .create(
            &NewMission {
                title: "M".into(),
                ..Default::default()
            },
            1,
        )
        .unwrap();
    let pass = store.open_pass(&mission.id, &manual(), 2).unwrap().unwrap();
    (mission, pass)
}

fn keys(steps: &[Step]) -> Vec<&str> {
    steps.iter().map(|s| s.key.as_str()).collect()
}

/// B fails, C repairs, B succeeds, then C leaves the plan: the pass must still tell the whole story.
#[test]
fn history_survives_later_plan_changes() {
    let mut store = Store::in_memory().unwrap();
    let (mission, pass) = running(&mut store);
    store
        .change_plan(&mission.id, &[task("a", &[])], &[], 3)
        .unwrap();
    let first = store
        .change_plan(&mission.id, &[task("b", &["a"])], &[], 4)
        .unwrap();

    let b1 = store
        .start_attempt(&pass.id, "b", Some("ses_1"), None, 5)
        .unwrap();
    // The check worked; what it concluded is another matter.
    store
        .settle(
            b1.id,
            &ended(AttemptState::Succeeded, Some("changes-required")),
            6,
        )
        .unwrap();
    store
        .change_plan(&mission.id, &[task("c", &["b"])], &[], 7)
        .unwrap();
    let c = store.start_attempt(&pass.id, "c", None, None, 8).unwrap();
    store
        .settle(c.id, &ended(AttemptState::Succeeded, None), 9)
        .unwrap();
    let b2 = store
        .start_attempt(&pass.id, "b", Some("ses_2"), None, 10)
        .unwrap();
    store
        .settle(b2.id, &ended(AttemptState::Succeeded, Some("pass")), 11)
        .unwrap();
    let last = store
        .change_plan(&mission.id, &[], &["c".into()], 12)
        .unwrap();

    assert_eq!(keys(&store.plan(&mission.id, first).unwrap()), ["a", "b"]);
    assert_eq!(
        keys(&store.plan(&mission.id, last - 1).unwrap()),
        ["a", "b", "c"]
    );
    assert_eq!(
        store.plan(&mission.id, last).unwrap(),
        [task("a", &[]), task("b", &["a"])]
    );
    let story: Vec<_> = store.attempts(&pass.id).unwrap();
    let story: Vec<_> = story
        .iter()
        .map(|t| (t.step.as_str(), t.number, t.plan, t.verdict.as_deref()))
        .collect();
    assert_eq!(
        story,
        [
            ("b", 1, 2, Some("changes-required")),
            ("c", 1, 3, None),
            ("b", 2, 3, Some("pass"))
        ]
    );
    assert!(matches!(
        store.change_plan(&mission.id, &[task("c", &[])], &[], 13),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn each_round_of_a_loop_keeps_its_own_steps() {
    let mut store = Store::in_memory().unwrap();
    let mission = store.create(&NewMission::default(), 1).unwrap();
    let review = |round: u32, blocked_by: &[&str]| Step {
        stage: Some("review".into()),
        round,
        ..task(&format!("review-{round}"), blocked_by)
    };
    let steps = [review(1, &[]), review(2, &["review-1"])];
    for step in &steps {
        store
            .change_plan(&mission.id, std::slice::from_ref(step), &[], 2)
            .unwrap();
    }
    assert_eq!(store.plan(&mission.id, 2).unwrap(), steps);

    let bare = r#"{"key":"a","title":"A","kind":"task","role":"implementer","brief":"Do a"}"#;
    let bare: Step = serde_json::from_str(bare).unwrap();
    assert_eq!((bare.stage, bare.round), (None, 1));
}

#[test]
fn a_cause_launches_once_and_passes_never_overlap() {
    let mut store = Store::in_memory().unwrap();
    let mission = store.create(&NewMission::default(), 1).unwrap();
    let tick = Trigger {
        kind: "schedule".into(),
        cause: Some("daily@2026-12-24T04:15".into()),
    };
    let pass = store.open_pass(&mission.id, &tick, 2).unwrap().unwrap();
    assert!(store.open_pass(&mission.id, &tick, 3).unwrap().is_none());
    assert!(matches!(
        store.open_pass(&mission.id, &manual(), 3),
        Err(Error::Conflict(_))
    ));

    store
        .close_pass(&pass.id, PassOutcome::Completed, "ok", Status::Idle, 4)
        .unwrap();
    assert!(store.open_pass(&mission.id, &tick, 5).unwrap().is_none());
    // Manual launches have no cause and can repeat.
    for number in 2..4 {
        let next = store.open_pass(&mission.id, &manual(), 6).unwrap().unwrap();
        assert_eq!(next.number, number);
        store
            .close_pass(&next.id, PassOutcome::Failed, "", Status::Idle, 7)
            .unwrap();
    }
}

/// The pass ends while a delivery is under way: whatever comes next must check it first.
#[test]
fn an_uncertain_effect_is_never_retried_blindly() {
    let mut store = Store::in_memory().unwrap();
    let (mission, pass) = running(&mut store);
    for step in ["publish", "publish-again"] {
        store
            .change_plan(&mission.id, &[task(step, &[])], &[], 3)
            .unwrap();
    }
    let effect = Some("delivery-1");
    let sent = store
        .start_attempt(&pass.id, "publish", None, effect, 4)
        .unwrap();
    store
        .close_pass(&pass.id, PassOutcome::Stopped, "", Status::Stopped, 5)
        .unwrap();
    assert_eq!(
        store.attempts(&pass.id).unwrap()[0].state,
        AttemptState::Unconfirmed
    );

    let next = store.open_pass(&mission.id, &manual(), 6).unwrap().unwrap();
    let refused = |store: &mut Store, step, effect| {
        matches!(
            store.start_attempt(&next.id, step, None, effect, 7),
            Err(Error::Conflict(_))
        )
    };
    assert!(refused(&mut store, "publish", None));
    assert!(refused(&mut store, "publish-again", effect));
    assert!(matches!(
        store.settle(sent.id, &ended(AttemptState::Running, None), 8),
        Err(Error::Conflict(_))
    ));

    let checked = store
        .settle(sent.id, &ended(AttemptState::Succeeded, None), 9)
        .unwrap();
    assert_eq!(
        (checked.effect.as_deref(), checked.ended),
        (effect, Some(9))
    );
    assert!(refused(&mut store, "publish-again", effect));
    assert!(matches!(
        store.settle(sent.id, &ended(AttemptState::Failed, None), 10),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn an_effect_that_did_not_happen_can_be_tried_again() {
    let mut store = Store::in_memory().unwrap();
    let (mission, pass) = running(&mut store);
    store
        .change_plan(&mission.id, &[task("publish", &[])], &[], 3)
        .unwrap();
    for number in 1..3 {
        let attempt = store
            .start_attempt(&pass.id, "publish", None, Some("delivery-1"), 4)
            .unwrap();
        assert_eq!(attempt.number, number);
        store
            .settle(attempt.id, &ended(AttemptState::Failed, None), 5)
            .unwrap();
    }
}

/// The store is reopened at each point where the server can die around a delivery.
#[test]
fn a_restart_finds_the_same_turn_until_it_is_confirmed() {
    let dir = std::env::temp_dir().join(format!("codenomad-missions-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("missions.db");
    let (pass, turn) = {
        let mut store = Store::open(&path).unwrap();
        let (_, pass) = running(&mut store);
        assert_eq!(store.turn(&pass.id, "s1").unwrap(), None);
        let turn = store
            .prepare_turn(&pass.id, &owed("s1", "Continue"), 3)
            .unwrap();
        (pass, turn)
    };
    {
        let mut store = Store::open(&path).unwrap();
        let found = store.turn(&pass.id, "s1").unwrap();
        assert_eq!(found, Some(turn.clone()));
        assert_eq!(
            next_move(found.as_ref(), &run(0), &idle("s1", false)),
            Move::Continue
        );
        let again = store.prepare_turn(&pass.id, &owed("s1", "Other text"), 4);
        assert_eq!(again.unwrap(), turn);
        // The user interrupted the agent while the server was down: the old turn must not wake it.
        let latest = store.turn(&pass.id, "s2").unwrap();
        assert_eq!(
            next_move(latest.as_ref(), &run(0), &idle("s2", true)),
            Move::Pause(PauseReason::Interrupted)
        );
        store.confirm_turn(&turn.message, 5).unwrap();
    }
    let store = Store::open(&path).unwrap();
    let sent = store.turn(&pass.id, "s1").unwrap();
    assert_eq!(
        next_move(sent.as_ref(), &run(0), &idle("s1", false)),
        Move::Wait
    );
    drop(store);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_new_pass_owes_its_own_turn_for_the_same_stop() {
    let mut store = Store::in_memory().unwrap();
    let (mission, first) = running(&mut store);
    let old = store
        .prepare_turn(&first.id, &owed("s1", "First"), 3)
        .unwrap();
    store.confirm_turn(&old.message, 4).unwrap();
    store
        .close_pass(&first.id, PassOutcome::Completed, "", Status::Idle, 5)
        .unwrap();
    let second = store.open_pass(&mission.id, &manual(), 6).unwrap().unwrap();
    let new = store
        .prepare_turn(&second.id, &owed("s1", "Second"), 7)
        .unwrap();
    assert_eq!((new.text.as_str(), new.sent), ("Second", None));
    assert_ne!(new.message, old.message);
}

#[test]
fn a_paused_mission_starts_nothing() {
    let mut store = Store::in_memory().unwrap();
    let (mission, pass) = running(&mut store);
    store
        .change_plan(&mission.id, &[task("a", &[])], &[], 3)
        .unwrap();
    store
        .pause(&pass.id, PauseReason::Graceful, None, 4)
        .unwrap();
    let before = store.mission(&mission.id).unwrap().revision;
    store.pause(&pass.id, PauseReason::User, None, 4).unwrap();
    assert!(store.mission(&mission.id).unwrap().revision > before);
    // A late engine pause does not overwrite an existing pause reason.
    store.pause(&pass.id, PauseReason::Failed, None, 4).unwrap();
    assert_eq!(
        store.current_pass(&mission.id).unwrap().unwrap().paused,
        Some(PauseReason::User)
    );
    assert!(matches!(
        store.prepare_turn(&pass.id, &owed("s1", "Continue"), 5),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        store.start_attempt(&pass.id, "a", None, None, 5),
        Err(Error::Conflict(_))
    ));

    store.resume(&pass.id, None, 6).unwrap();
    store
        .prepare_turn(&pass.id, &owed("s1", "Continue"), 7)
        .unwrap();
}

/// Another server saw the same interruption and reacts only after the user resumed.
#[test]
fn a_resumed_agent_is_not_paused_again_by_the_same_interruption() {
    let mut store = Store::in_memory().unwrap();
    let (_, pass) = running(&mut store);
    let opening = store.prepare_opening(&pass.id, "ses_1", "s0", 2).unwrap();
    store.confirm_turn(&opening.message, 2).unwrap();
    let seen = idle("s1", true);
    assert_eq!(
        next_move(None, &run(0), &seen),
        Move::Pause(PauseReason::Interrupted)
    );
    let paused = store
        .pause(&pass.id, PauseReason::Interrupted, Some("s1"), 3)
        .unwrap();
    assert_eq!(paused.status, Status::Paused);

    store
        .resume(&pass.id, Some(&owed("s1", "Continue")), 4)
        .unwrap();
    let late = store
        .pause(&pass.id, PauseReason::Interrupted, Some("s1"), 5)
        .unwrap();
    assert_eq!(late.status, Status::Running);
    let turn = store.turn(&pass.id, "s1").unwrap();
    assert_eq!(next_move(turn.as_ref(), &run(0), &seen), Move::Continue);

    let again = store
        .pause(&pass.id, PauseReason::Interrupted, Some("s2"), 6)
        .unwrap();
    assert_eq!(again.status, Status::Paused);

    // Later still, the pass has ended: its interruption says nothing about the next one.
    store
        .close_pass(&pass.id, PassOutcome::Stopped, "", Status::Idle, 7)
        .unwrap();
    store.open_pass(&again.id, &manual(), 8).unwrap().unwrap();
    assert!(
        store
            .pause(&pass.id, PauseReason::Interrupted, Some("s2"), 9)
            .is_err()
    );
    assert_eq!(store.mission(&again.id).unwrap().status, Status::Running);
}

fn owed<'a>(stop: &'a str, text: &'a str) -> Owed<'a> {
    Owed {
        session: "ses_1",
        stop,
        text,
        failures: 0,
    }
}
fn idle(stop: &str, interrupted: bool) -> Observed {
    stopped(
        stop,
        if interrupted {
            Ending::Interrupted
        } else {
            Ending::Succeeded
        },
    )
}
fn stopped(stop: &str, ending: Ending) -> Observed {
    let stop = Some(Stop {
        id: stop.into(),
        ending,
        at: 0,
    });
    Observed {
        stop: stop.clone(),
        stop_again: stop,
        ..Default::default()
    }
}

#[test]
fn an_agent_continues_only_once_it_is_really_done() {
    let done = idle("s1", false);
    assert_eq!(next_move(None, &run(0), &Observed::default()), Move::Wait);
    assert_eq!(next_move(None, &run(0), &done), Move::Continue);
    let working = [
        Observed {
            jobs: 1,
            ..done.clone()
        },
        Observed {
            inbox: 1,
            ..done.clone()
        },
        Observed {
            active: true,
            ..done.clone()
        },
        // The user already wrote again after interrupting.
        Observed {
            active: true,
            ..idle("s1", true)
        },
        // Another turn ended while the server was reading.
        Observed {
            stop_again: idle("s2", true).stop,
            ..done
        },
    ];
    for seen in working {
        assert_eq!(next_move(None, &run(0), &seen), Move::Wait, "{seen:?}");
    }
    let interrupted = Observed {
        jobs: 1,
        ..idle("s1", true)
    };
    assert_eq!(
        next_move(None, &run(0), &interrupted),
        Move::Pause(PauseReason::Interrupted)
    );
}

/// Without these two pauses, a failing or idle agent would be continued forever.
#[test]
fn a_failing_or_stalled_agent_pauses_until_the_user_resumes() {
    let mut store = Store::in_memory().unwrap();
    let new = NewMission {
        session: Some("ses_1".into()),
        ..Default::default()
    };
    let mission = store.create(&new, 1).unwrap();
    let pass = store.open_pass(&mission.id, &manual(), 2).unwrap().unwrap();
    store
        .change_plan(&mission.id, &[task("a", &[])], &[], 3)
        .unwrap();
    let take_turns = |store: &mut Store, times: std::ops::Range<i64>| {
        for now in times {
            let turn = store
                .prepare_turn(&pass.id, &owed(&format!("s{now}"), "Continue"), now)
                .unwrap();
            store.confirm_turn(&turn.message, now).unwrap();
        }
        store.running().unwrap()[0].stalled
    };
    let next = idle("next", false);

    let stalled = take_turns(&mut store, 10..14);
    assert_eq!(
        (stalled, next_move(None, &run(4), &next)),
        (4, Move::Continue)
    );
    // Starting a step is progress.
    store.start_attempt(&pass.id, "a", None, None, 20).unwrap();
    assert_eq!(take_turns(&mut store, 30..35), 5);
    let paused = PauseReason::Stalled;
    assert_eq!(next_move(None, &run(5), &next), Move::Pause(paused));
    store.pause(&pass.id, paused, Some("next"), 40).unwrap();
    assert!(store.running().unwrap().is_empty());

    let answer = owed("next", "Continue");
    store.resume(&pass.id, Some(&answer), 41).unwrap();
    let turn = store.turn(&pass.id, "next").unwrap();
    assert_eq!(next_move(turn.as_ref(), &run(0), &next), Move::Continue);
    assert_eq!(take_turns(&mut store, 41..42), 0);
}

/// A provider that is down for a while must not stop a Mission for the night.
#[test]
fn a_failed_turn_is_tried_again_later_and_later_before_the_pause() {
    let mut store = Store::in_memory().unwrap();
    let (mission, pass) = running(&mut store);
    let minute = 60_000;
    let mut now = 10;
    for wait in [1, 4, 16, 64] {
        let run = store.running().unwrap().remove(0);
        let mut seen = stopped("broken", Ending::Failed);
        seen.now = wait * minute - 1;
        assert_eq!(next_move(None, &run, &seen), Move::Wait);
        seen.now += 1;
        assert_eq!(next_move(None, &run, &seen), Move::Continue);
        let stop = format!("s{now}");
        let owed = Owed {
            failures: run.failures + 1,
            ..owed(&stop, "Continue")
        };
        let turn = store.prepare_turn(&pass.id, &owed, now).unwrap();
        // One answer is lost: the agent got the turn all the same.
        if wait != 16 {
            store.confirm_turn(&turn.message, now).unwrap();
        }
        now += 1;
    }
    let run = store.running().unwrap().remove(0);
    let seen = stopped("broken", Ending::Failed);
    assert_eq!(
        (run.stalled, next_move(None, &run, &seen)),
        (0, Move::Pause(PauseReason::Failed))
    );

    // It worked before it failed: that is another failure.
    store
        .change_plan(&mission.id, &[task("a", &[])], &[], now)
        .unwrap();
    store.start_attempt(&pass.id, "a", None, None, now).unwrap();
    assert_eq!(store.running().unwrap()[0].failures, 0);
}

/// "Send the daily report" has the same name every day.
#[test]
fn an_effect_happens_once_per_launch() {
    let mut store = Store::in_memory().unwrap();
    let (mission, pass) = running(&mut store);
    let steps = [task("send", &[]), task("send-again", &[])];
    store.change_plan(&mission.id, &steps, &[], 3).unwrap();
    let effect = Some("daily-report");
    let sent = store
        .start_attempt(&pass.id, "send", None, effect, 4)
        .unwrap();
    store
        .settle(sent.id, &ended(AttemptState::Succeeded, None), 7)
        .unwrap();
    let twice = store.start_attempt(&pass.id, "send-again", None, effect, 6);
    assert!(matches!(twice, Err(Error::Conflict(_))));
    store
        .close_pass(&pass.id, PassOutcome::Completed, "", Status::Completed, 7)
        .unwrap();
    let next = store.open_pass(&mission.id, &manual(), 7).unwrap().unwrap();
    store
        .start_attempt(&next.id, "send-again", None, effect, 9)
        .unwrap();
}

#[test]
fn a_newer_format_is_refused() {
    let dir = std::env::temp_dir().join(format!("codenomad-missions-newer-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("missions.db");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("PRAGMA user_version = 99")
        .unwrap();
    assert!(matches!(Store::open(&path), Err(Error::Newer(99))));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A whole Mission through the tools: a review finds a fault, a second round fixes it.
#[test]
fn a_coordinator_drives_its_mission_with_the_tools() {
    let mut store = Store::in_memory().unwrap();
    let new = NewMission {
        session: Some("ses_1".into()),
        ..Default::default()
    };
    let mission = store.create(&new, 1).unwrap();
    store.open_pass(&mission.id, &manual(), 2).unwrap();
    let call = |store: &mut Store, tool: &str, arguments: serde_json::Value| {
        let action =
            serde_json::from_value(json!({ "tool": tool, "arguments": arguments })).unwrap();
        act(store, "ses_1", action, 3).map_err(|error| error.to_string())
    };
    let step = |key: &str, stage: &str, round: u32, blocked_by: &[&str]| json!({ "key": key, "title": key, "role": "r", "brief": "b", "stage": stage, "round": round, "blocked_by": blocked_by });
    let states = |view: serde_json::Value| -> Vec<String> {
        let steps = view["steps"].as_array().unwrap();
        steps
            .iter()
            .map(|s| {
                format!(
                    "{} {}",
                    s["key"].as_str().unwrap(),
                    s["state"].as_str().unwrap()
                )
            })
            .collect()
    };
    let done = |step: &str, verdict: &str| json!({ "step": step, "state": "succeeded", "verdict": verdict, "summary": "s" });

    // The links are checked once the whole change is in: a step can come before the one it waits for.
    let view = call(
        &mut store,
        "plan",
        json!({ "set": [step("review-1", "review", 1, &["fix-1"]), step("fix-1", "fix", 1, &[])] }),
    );
    assert_eq!(states(view.unwrap()), ["review-1 waiting", "fix-1 ready"]);
    let early = call(&mut store, "start", json!({ "step": "review-1" })).unwrap_err();
    assert!(early.contains("waits for fix-1"), "{early}");

    for (step, verdict) in [("fix-1", "done"), ("review-1", "changes-required")] {
        let started = call(&mut store, "start", json!({ "step": step })).unwrap();
        assert!(
            started["assignment"]
                .as_str()
                .unwrap()
                .contains("<step-brief>b</step-brief>")
        );
        let linked = call(
            &mut store,
            "start",
            json!({ "step": step, "session": "ses_2" }),
        )
        .unwrap();
        assert_eq!(
            (
                &linked["number"],
                &linked["session"],
                &linked["already_started"]
            ),
            (&json!(1), &json!("ses_2"), &json!(true))
        );
        assert!(call(&mut store, "plan", json!({ "retire": [step] })).is_err());
        assert!(
            call(
                &mut store,
                "finish",
                json!({ "outcome": "completed", "summary": "" })
            )
            .is_err()
        );
        call(&mut store, "report", done(step, verdict)).unwrap();
        // The answer was lost and the agent reports again: nothing is recorded twice.
        assert!(call(&mut store, "report", done(step, verdict)).is_err());
    }
    let loops = call(
        &mut store,
        "plan",
        json!({ "set": [{ "key": "fix-1", "blocked_by": ["review-1"] }] }),
    );
    assert!(loops.unwrap_err().contains("wait for each other"));
    let unknown = call(
        &mut store,
        "plan",
        json!({ "set": [step("a", "fix", 2, &[]), step("b", "fix", 2, &["nope"])] }),
    );
    assert!(unknown.unwrap_err().contains("not in the plan"));

    // Neither refused change left a trace.
    let view = call(
        &mut store,
        "plan",
        json!({ "set": [step("fix-2", "fix", 2, &["review-1"]), step("review-2", "review", 2, &["fix-2"])] }),
    );
    assert_eq!(
        states(view.unwrap()),
        [
            "review-1 succeeded",
            "fix-1 succeeded",
            "fix-2 ready",
            "review-2 waiting"
        ]
    );
    let open = call(
        &mut store,
        "finish",
        json!({ "outcome": "completed", "summary": "" }),
    )
    .unwrap_err();
    assert!(open.contains("fix-2, review-2"), "{open}");
    for step in ["fix-2", "review-2"] {
        call(&mut store, "start", json!({ "step": step })).unwrap();
        call(&mut store, "report", done(step, "pass")).unwrap();
    }
    // Only the given field changes.
    let view = call(
        &mut store,
        "plan",
        json!({ "set": [{ "key": "fix-2", "title": "New" }] }),
    )
    .unwrap();
    assert_eq!(
        (&view["steps"][2]["title"], &view["steps"][2]["round"]),
        (&json!("New"), &json!(2))
    );

    call(
        &mut store,
        "finish",
        json!({ "outcome": "completed", "summary": "ok" }),
    )
    .unwrap();
    assert_eq!(
        store.mission(&mission.id).unwrap().status,
        Status::Completed
    );
    assert!(call(&mut store, "read", json!({})).is_err());
}

#[test]
fn only_the_coordinator_of_a_running_mission_changes_it() {
    let mut store = Store::in_memory().unwrap();
    let new = NewMission {
        session: Some("ses_1".into()),
        ..Default::default()
    };
    let mission = store.create(&new, 1).unwrap();
    let pass = store.open_pass(&mission.id, &manual(), 2).unwrap().unwrap();
    let other = store.create(&new, 1).unwrap();
    assert!(matches!(
        store.open_pass(&other.id, &manual(), 3),
        Err(Error::Conflict(_))
    ));

    let read = || Action::Read { step: None };
    let finish = || {
        serde_json::from_value(
            json!({ "tool": "finish", "arguments": { "outcome": "failed", "summary": "" } }),
        )
        .unwrap()
    };
    assert!(act(&mut store, "ses_subagent", read(), 4).is_err());
    store
        .change_plan(&mission.id, &[task("a", &[])], &[], 4)
        .unwrap();
    let start = || {
        serde_json::from_value(
            json!({ "tool": "start", "arguments": { "step": "a", "effect": " " } }),
        )
        .unwrap()
    };
    assert_eq!(
        act(&mut store, "ses_1", start(), 4).unwrap()["effect"],
        json!(null)
    );
    store.pause(&pass.id, PauseReason::User, None, 5).unwrap();
    assert!(act(&mut store, "ses_1", read(), 6).is_ok());
    assert!(act(&mut store, "ses_1", start(), 6).is_err());
    let plan =
        json!({ "tool": "plan", "arguments": { "set": [{ "key": "a", "brief": "Another way" }] } });
    act(
        &mut store,
        "ses_1",
        serde_json::from_value(plan).unwrap(),
        7,
    )
    .unwrap();
    act(&mut store, "ses_1", finish(), 8).unwrap();
}

/// A delivery whose answer was lost in one pass is checked in the next: its steps go on from there.
#[test]
fn a_later_pass_settles_what_an_earlier_one_left_open() {
    let mut store = Store::in_memory().unwrap();
    let new = NewMission {
        session: Some("ses_1".into()),
        ..Default::default()
    };
    let mission = store.create(&new, 1).unwrap();
    let first = store.open_pass(&mission.id, &manual(), 2).unwrap().unwrap();
    let steps = [task("publish", &[]), task("notify", &["publish"])];
    store.change_plan(&mission.id, &steps, &[], 3).unwrap();
    let publish = Some("delivery-1");
    store
        .start_attempt(&first.id, "publish", None, publish, 4)
        .unwrap();
    store
        .close_pass(&first.id, PassOutcome::Failed, "", Status::Failed, 5)
        .unwrap();
    let tick = Trigger {
        kind: "schedule".into(),
        cause: None,
    };
    store.open_pass(&mission.id, &tick, 6).unwrap();
    let mut call = |tool: &str, arguments: serde_json::Value| {
        let action =
            serde_json::from_value(json!({ "tool": tool, "arguments": arguments })).unwrap();
        act(&mut store, "ses_1", action, 7)
    };
    let done = |step: &str| json!({ "step": step, "state": "succeeded", "summary": "s" });
    call("report", done("publish")).unwrap();
    call("start", json!({ "step": "notify" })).unwrap();
    call("report", done("notify")).unwrap();
    call("finish", json!({ "outcome": "completed", "summary": "" })).unwrap();
}

/// The opening is what tells the agent what to do: it must arrive once, whatever happens around the launch.
#[test]
fn a_pass_opens_once_before_anything_else() {
    let mut store = Store::in_memory().unwrap();
    let new = NewMission {
        objective: "OBJECTIVE".into(),
        ..Default::default()
    };
    let mission = store.create(&new, 1).unwrap();
    let pass = store.open_pass(&mission.id, &manual(), 2).unwrap().unwrap();
    let run = store.running().unwrap().remove(0);
    assert_eq!((run.session, run.opened), (None, false));
    let session = session_id(&pass.id);
    store.give_session(&pass.id, &session).unwrap();
    store.give_session(&pass.id, "ses_late").unwrap();

    let first = store
        .prepare_opening(&pass.id, &session, "start", 3)
        .unwrap();
    assert!(first.text.contains("you coordinate it"));
    // The user paused, resumed and wrote in the conversation before the opening left.
    store.pause(&pass.id, PauseReason::User, None, 4).unwrap();
    assert!(store.prepare_opening(&pass.id, &session, "s1", 5).is_err());
    store
        .resume(&pass.id, Some(&owed("s1", "Continue")), 6)
        .unwrap();
    let again = store.prepare_opening(&pass.id, &session, "s1", 7).unwrap();
    assert_eq!(again, first);
    assert!(!store.running().unwrap()[0].opened);

    store.confirm_turn(&first.message, 8).unwrap();
    let run = store.running().unwrap().remove(0);
    assert_eq!((run.session, run.opened), (Some(session), true));
}

/// A relaunched Mission carries on from its results; a calendar only keeps what was left to do.
#[test]
fn only_a_scheduled_pass_starts_the_plan_again() {
    let mut store = Store::in_memory().unwrap();
    let (mission, pass) = running(&mut store);
    store
        .change_plan(&mission.id, &[task("a", &[]), task("b", &["a"])], &[], 3)
        .unwrap();
    let a = store.start_attempt(&pass.id, "a", None, None, 4).unwrap();
    store
        .settle(a.id, &ended(AttemptState::Succeeded, Some("pass")), 5)
        .unwrap();
    store
        .close_pass(&pass.id, PassOutcome::Failed, "", Status::Failed, 6)
        .unwrap();
    let states = |store: &Store| -> Vec<String> {
        let mission = store.mission(&mission.id).unwrap();
        let read = document(store, &mission, "/project").unwrap();
        let nodes = read["nodes"].as_array().unwrap();
        nodes
            .iter()
            .map(|node| node["status"].as_str().unwrap().to_owned())
            .collect()
    };
    let second = store.open_pass(&mission.id, &manual(), 7).unwrap().unwrap();
    assert_eq!(states(&store), ["completed", "ready"]);
    store
        .close_pass(&second.id, PassOutcome::Completed, "", Status::Idle, 8)
        .unwrap();
    let tick = Trigger {
        kind: "schedule".into(),
        cause: Some("tick-1".into()),
    };
    store.open_pass(&mission.id, &tick, 9).unwrap();
    // What was done leaves the plan, and what was left no longer waits for it.
    assert_eq!(states(&store), ["ready"]);
}

/// The application refuses a decision taken from an older state, so every visible change must move the revision.
#[test]
fn every_visible_change_moves_the_revision() {
    let mut store = Store::in_memory().unwrap();
    let mission = store.create(&NewMission::default(), 1).unwrap();
    let mut last = mission.revision;
    let mut moved = |store: &Store, change: &str| {
        let revision = store.mission(&mission.id).unwrap().revision;
        assert!(revision > last, "{change}");
        last = revision;
    };
    let pass = store.open_pass(&mission.id, &manual(), 2).unwrap().unwrap();
    moved(&store, "launch");
    store
        .change_plan(&mission.id, &[task("a", &[])], &[], 3)
        .unwrap();
    moved(&store, "plan");
    let a = store.start_attempt(&pass.id, "a", None, None, 4).unwrap();
    moved(&store, "start");
    store.link_session(a.id, "ses_2").unwrap();
    moved(&store, "conversation");
    store
        .settle(a.id, &ended(AttemptState::Succeeded, None), 5)
        .unwrap();
    moved(&store, "report");
    let title = Edit {
        title: Some("T".into()),
        ..Default::default()
    };
    store.edit(&mission.id, None, &title, 6).unwrap();
    moved(&store, "edit");
    assert!(matches!(
        store.edit(&mission.id, Some(mission.revision), &title, 7),
        Err(Error::Stale)
    ));
    store.pause(&pass.id, PauseReason::User, None, 8).unwrap();
    moved(&store, "pause");
    store.resume(&pass.id, None, 9).unwrap();
    moved(&store, "resume");
    store.stop(&mission.id, 10).unwrap();
    moved(&store, "stop");
}

fn every_hour(id: &str) -> Rule {
    serde_json::from_value(json!({
        "id": id, "name": "Hourly", "kind": "mission", "trigger": { "type": "every", "every": "1 hour" },
        "conditions": [{ "kind": "files-changed", "paths": ["a"] }],
    }))
    .unwrap()
}

const HOUR: i64 = 3_600_000;

fn changed(seen: i64) -> Look {
    Look::Changed {
        seen: vec![json!(seen)],
        event: Some("EVENT".into()),
    }
}

/// Each due date is used once, whatever it leads to, and the Mission waits for the next one between two launches.
#[test]
fn a_calendar_launches_each_date_once() {
    let mut store = Store::in_memory().unwrap();
    let new = NewMission {
        session: Some("ses_1".into()),
        calendar: vec![every_hour("hourly")],
        ..Default::default()
    };
    let mission = store.create(&new, 0).unwrap();
    assert_eq!(mission.status, Status::Idle);
    assert!(store.due(HOUR - 1).unwrap().is_empty());
    let due = |store: &Store, now: i64| store.due(now).unwrap().remove(0).1;

    let first = due(&store, HOUR);
    let outcome = store.tick(&first, Look::Unread, HOUR).unwrap();
    assert_eq!(outcome, Some(TickOutcome::Unread));
    // A second server, or a late task, holds the same date.
    assert_eq!(store.tick(&first, changed(1), HOUR).unwrap(), None);

    let second = due(&store, 2 * HOUR);
    let seen = vec![json!(1)];
    store
        .tick(&second, Look::Unchanged { seen }, 2 * HOUR)
        .unwrap();
    let third = due(&store, 3 * HOUR);
    assert_eq!(third.seen, [json!(1)]);
    let outcome = store.tick(&third, changed(2), 3 * HOUR).unwrap();
    assert_eq!(outcome, Some(TickOutcome::Fired));
    let pass = store.current_pass(&mission.id).unwrap().unwrap();
    let opening = store
        .prepare_opening(&pass.id, "ses_1", "s0", 3 * HOUR)
        .unwrap();
    assert!(opening.text.contains("EVENT"));

    // Still running at the next date: that date is skipped, and what changed stays news.
    let fourth = due(&store, 4 * HOUR);
    let outcome = store.tick(&fourth, changed(3), 4 * HOUR).unwrap();
    assert_eq!(outcome, Some(TickOutcome::Skipped));
    assert_eq!(store.calendar(&mission.id).unwrap()[0].seen, [json!(2)]);
    store
        .close_pass(&pass.id, PassOutcome::Failed, "", Status::Failed, 4 * HOUR)
        .unwrap();
    assert_eq!(store.mission(&mission.id).unwrap().status, Status::Idle);

    // Suspended for days: nothing is due, then only the next date.
    store.suspend(&mission.id, true, 4 * HOUR).unwrap();
    assert!(store.due(90 * HOUR).unwrap().is_empty());
    store.suspend(&mission.id, false, 90 * HOUR).unwrap();
    assert!(store.due(90 * HOUR).unwrap().is_empty());
    assert_eq!(due(&store, 91 * HOUR).due, Some(91 * HOUR));
}

#[test]
fn an_edited_calendar_keeps_what_did_not_change() {
    let mut store = Store::in_memory().unwrap();
    let once: Rule = serde_json::from_value(json!({
        "id": "once", "name": "Once", "kind": "prompt", "prompt": "PROMPT",
        "trigger": { "type": "at", "at": "in 2 hours" },
    }))
    .unwrap();
    let new = NewMission {
        calendar: vec![every_hour("hourly"), once.clone()],
        ..Default::default()
    };
    let mission = store.create(&new, 0).unwrap();
    let hourly = store.due(HOUR).unwrap().remove(0).1;
    let seen = vec![json!(1)];
    store.tick(&hourly, Look::Unchanged { seen }, HOUR).unwrap();

    let mut renamed = every_hour("hourly");
    renamed.name = "Renamed".into();
    let edit = |calendar: Vec<Rule>| Edit {
        calendar: Some(calendar),
        ..Default::default()
    };
    store
        .edit(
            &mission.id,
            None,
            &edit(vec![renamed, once.clone()]),
            HOUR + 5,
        )
        .unwrap();
    let rules = store.calendar(&mission.id).unwrap();
    assert_eq!(rules[0].rule.name, "Renamed");
    assert_eq!(
        (rules[0].due, rules[0].seen.len(), rules[0].ticks),
        (Some(2 * HOUR), 1, 1)
    );
    assert_eq!(rules[1].due, Some(2 * HOUR));

    // The single launch is the last one left: the Mission then ends as this pass ends.
    store
        .edit(&mission.id, None, &edit(vec![once.clone()]), HOUR + 6)
        .unwrap();
    let due = store.due(2 * HOUR).unwrap().remove(0).1;
    let now = Look::Changed {
        seen: vec![],
        event: None,
    };
    store.tick(&due, now, 2 * HOUR).unwrap();
    let pass = store.current_pass(&mission.id).unwrap().unwrap();
    assert_eq!(pass.note.as_deref(), Some("PROMPT"));
    store
        .close_pass(
            &pass.id,
            PassOutcome::Completed,
            "",
            Status::Completed,
            3 * HOUR,
        )
        .unwrap();
    assert_eq!(
        store.mission(&mission.id).unwrap().status,
        Status::Completed
    );
    // Saving the form again does not launch it again.
    store
        .edit(&mission.id, None, &edit(vec![once.clone()]), 4 * HOUR)
        .unwrap();
    assert_eq!(store.calendar(&mission.id).unwrap()[0].due, None);

    // A rule added to a Mission that ended launches it; without one, it is over again.
    let mut hourly = every_hour("hourly");
    let rules = vec![once.clone(), hourly.clone()];
    store
        .edit(&mission.id, None, &edit(rules), 5 * HOUR)
        .unwrap();
    assert_eq!(store.due(6 * HOUR).unwrap().len(), 1);
    hourly.enabled = false;
    let over = store
        .edit(&mission.id, None, &edit(vec![once, hourly]), 5 * HOUR)
        .unwrap();
    assert_eq!(over.status, Status::Completed);
}

fn run(stalled: i64) -> Running {
    Running {
        mission: String::new(),
        pass: String::new(),
        session: None,
        opened: true,
        stalled,
        failures: 0,
        waits: false,
    }
}

fn try_call(
    store: &mut Store,
    session: &str,
    tool: &str,
    arguments: serde_json::Value,
    now: i64,
) -> std::result::Result<serde_json::Value, String> {
    let action = serde_json::from_value(json!({ "tool": tool, "arguments": arguments })).unwrap();
    act(store, session, action, now).map_err(|error| error.to_string())
}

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

    // Launched again on its own, it must not be interrupted for the earlier stop. Neither must another Mission that
    // took over its conversation.
    store.open_pass(&a, &manual(), 9).unwrap().unwrap();
    assert_eq!(store.halts().unwrap().len(), 1);
    let new = NewMission {
        session: Some("ses_b".into()),
        ..Default::default()
    };
    let other = store.create(&new, 10).unwrap();
    store.open_pass(&other.id, &manual(), 10).unwrap().unwrap();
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
    assert!(removed[0].0.id == a && !removed[0].1);
    assert_eq!(keys(&plan(&store)), ["b", "c"]);
    assert_eq!(store.remove(&mission.id, 11).unwrap().len(), 2);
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
