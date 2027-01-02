use super::{ended, idle, manual, task, try_call};
use crate::playbook::{assignment, opening};
use crate::*;
use serde_json::json;

#[test]
fn unattended_mode_persists_bumps_revision_and_updates_prompts_and_documents() {
    let mut store = Store::in_memory().unwrap();
    let base = store
        .create(
            &NewMission {
                project: "prj".into(),
                title: "Normal".into(),
                objective: "Goal".into(),
                playbook: "custom".into(),
                directory: "/repo".into(),
                ..Default::default()
            },
            1,
        )
        .unwrap();
    assert!(!base.unattended);
    assert_eq!(base.revision, 1);
    let doc = document(&store, &base, "/repo").unwrap();
    assert!(doc.get("unattended").is_none());
    let row = listed(&store, &base, "/repo").unwrap();
    assert!(row.get("unattended").is_none());
    assert!(!instructions(&base).contains("Unattended mode:"));

    // Editing to the same value does not bump revision.
    let same = store
        .edit(
            &base.id,
            Some(base.revision),
            &Edit {
                unattended: Some(false),
                ..Default::default()
            },
            2,
        )
        .unwrap();
    assert_eq!(same.revision, base.revision);

    // Turning unattended on persists, bumps revision, and propagates to prompts and documents.
    let on = store
        .edit(
            &base.id,
            Some(base.revision),
            &Edit {
                unattended: Some(true),
                ..Default::default()
            },
            3,
        )
        .unwrap();
    assert!(on.unattended);
    assert!(on.revision > base.revision);
    assert_eq!(
        document(&store, &on, "/repo").unwrap()["unattended"],
        json!(true)
    );
    assert_eq!(
        listed(&store, &on, "/repo").unwrap()["unattended"],
        json!(true)
    );
    assert!(instructions(&on).contains("Unattended mode:"));
    assert!(
        assignment(&on, &task("a", &[]))
            .unwrap()
            .contains("Unattended mode:")
    );

    // Creating directly with unattended: true starts at revision 1.
    let created = store
        .create(
            &NewMission {
                project: "prj".into(),
                title: "Nightly".into(),
                objective: "Watch CI".into(),
                playbook: "custom".into(),
                directory: "/repo".into(),
                unattended: true,
                ..Default::default()
            },
            4,
        )
        .unwrap();
    assert!(created.unattended);
    assert_eq!(created.revision, 1);

    // Turning unattended back off removes the flag from documents and bumps revision.
    let off = store
        .edit(
            &created.id,
            Some(created.revision),
            &Edit {
                unattended: Some(false),
                ..Default::default()
            },
            5,
        )
        .unwrap();
    assert!(!off.unattended);
    assert!(off.revision > created.revision);
    assert!(
        document(&store, &off, "/repo")
            .unwrap()
            .get("unattended")
            .is_none()
    );
}

#[test]
fn unattended_blocked_only_pauses_as_waiting_input_and_respects_inverse_cases() {
    let mut store = Store::in_memory().unwrap();
    let mission = store
        .create(
            &NewMission {
                project: "prj".into(),
                title: "Nightly".into(),
                objective: "Check".into(),
                playbook: "custom".into(),
                directory: "/repo".into(),
                session: Some("ses_u".into()),
                unattended: true,
                ..Default::default()
            },
            1,
        )
        .unwrap();
    let pass = store.open_pass(&mission.id, &manual(), 2).unwrap().unwrap();
    try_call(
        &mut store,
        "ses_u",
        "plan",
        json!({
            "set": [
                { "key": "a", "title": "Need decision", "brief": "Ask", "role": "specialist" },
                { "key": "b", "title": "After A", "brief": "Do B", "role": "specialist", "blocked_by": ["a"] },
                { "key": "c", "title": "Independent", "brief": "Do C", "role": "specialist" }
            ]
        }),
        3,
    )
    .unwrap();
    let att_a = store
        .start_attempt(&pass.id, "a", Some("ses_a"), None, 4)
        .unwrap();
    store
        .settle(att_a.id, &ended(AttemptState::Failed, Some("blocked")), 5)
        .unwrap();

    // Independent step `c` is still ready -> blocked_only must stay false.
    let running = store.running().unwrap();
    assert!(running[0].unattended);
    assert!(!running[0].blocked_only);
    let seen = idle("stop_1", false);
    assert_eq!(next_move(None, &running[0], &seen), Move::Continue);

    // Once `c` succeeds, only `a` (blocked) and `b` (waiting on `a`) remain -> blocked_only is true.
    let att_c = store
        .start_attempt(&pass.id, "c", Some("ses_c"), None, 6)
        .unwrap();
    store
        .settle(att_c.id, &ended(AttemptState::Succeeded, Some("pass")), 7)
        .unwrap();
    let running = store.running().unwrap();
    assert!(running[0].blocked_only);
    assert_eq!(
        next_move(None, &running[0], &seen),
        Move::Pause(PauseReason::WaitingInput)
    );

    // Inverse case: without unattended mode, next_move continues normally instead of WaitingInput.
    let normal_run = Running {
        unattended: false,
        ..running[0].clone()
    };
    assert_eq!(next_move(None, &normal_run, &seen), Move::Continue);

    // Pausing with WaitingInput exposes waitingInput and autonomy.phase = "waiting_input".
    let paused = store
        .pause(&pass.id, PauseReason::WaitingInput, Some("stop_1"), 8)
        .unwrap();
    assert_eq!(paused.status, Status::Paused);
    let doc = document(&store, &paused, "/repo").unwrap();
    assert_eq!(doc["waitingInput"], json!(true));
    assert_eq!(doc["autonomy"]["phase"], json!("waiting_input"));
    assert_eq!(
        listed(&store, &paused, "/repo").unwrap()["waitingInput"],
        json!(true)
    );
    // Not a live OpenCode request pause -> waiting_requests stays empty.
    assert!(store.waiting_requests().unwrap().is_empty());
}

#[test]
fn waiting_request_round_trip_and_manual_pause_override() {
    let mut store = Store::in_memory().unwrap();
    let mission = store
        .create(
            &NewMission {
                project: "prj".into(),
                title: "Nightly".into(),
                objective: "Check".into(),
                playbook: "custom".into(),
                directory: "/repo".into(),
                session: Some("ses_w".into()),
                unattended: true,
                ..Default::default()
            },
            1,
        )
        .unwrap();
    let pass = store.open_pass(&mission.id, &manual(), 2).unwrap().unwrap();
    try_call(
        &mut store,
        "ses_w",
        "plan",
        json!({ "set": [{ "key": "a", "title": "Work", "brief": "Run", "role": "specialist" }] }),
        3,
    )
    .unwrap();
    store
        .start_attempt(&pass.id, "a", Some("ses_worker_1"), None, 4)
        .unwrap();

    assert!(store.pause_waiting_request(&pass.id, 5).unwrap());
    let waiting = store.waiting_requests().unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].0, mission.id);
    assert_eq!(waiting[0].1, pass.id);
    assert_eq!(waiting[0].2, "ses_w");
    assert_eq!(waiting[0].3, vec!["ses_worker_1".to_owned()]);
    assert_eq!(
        listed(&store, &store.mission(&mission.id).unwrap(), "/repo").unwrap()["waitingInput"],
        json!(true)
    );

    // Clearing the live request resumes cleanly without creating a synthetic turn.
    assert!(store.resume_waiting_request(&pass.id, 6).unwrap());
    assert_eq!(store.mission(&mission.id).unwrap().status, Status::Running);
    assert!(store.waiting_requests().unwrap().is_empty());

    // Inverse case: if the user manually pauses (immediate or graceful) while WaitingInput, auto-resume refuses.
    assert!(store.pause_waiting_request(&pass.id, 7).unwrap());
    let graceful_paused = store
        .pause_and_halt(&pass.id, PauseReason::Graceful, false, 8)
        .unwrap();
    assert_eq!(graceful_paused.status, Status::Paused);
    assert_eq!(
        store.current_pass(&mission.id).unwrap().unwrap().paused,
        Some(PauseReason::Graceful)
    );
    assert!(store.waiting_requests().unwrap().is_empty());
    assert!(!store.resume_waiting_request(&pass.id, 9).unwrap());
    assert_eq!(store.mission(&mission.id).unwrap().status, Status::Paused);

    store.resume(&pass.id, None, 10).unwrap();
    assert!(store.pause_waiting_request(&pass.id, 11).unwrap());
    let manual_paused = store
        .pause_and_halt(&pass.id, PauseReason::User, true, 12)
        .unwrap();
    assert_eq!(manual_paused.status, Status::Paused);
    assert_eq!(
        store.current_pass(&mission.id).unwrap().unwrap().paused,
        Some(PauseReason::User)
    );
    assert!(store.waiting_requests().unwrap().is_empty());
    assert!(!store.resume_waiting_request(&pass.id, 13).unwrap());
    assert_eq!(store.mission(&mission.id).unwrap().status, Status::Paused);
}

#[test]
fn resume_with_message_and_open_pass_with_note_deliver_user_guidance() {
    let mut store = Store::in_memory().unwrap();
    let mission = store
        .create(
            &NewMission {
                project: "prj".into(),
                title: "Workflow".into(),
                objective: "Ship".into(),
                playbook: "custom".into(),
                directory: "/repo".into(),
                session: Some("ses_m".into()),
                ..Default::default()
            },
            1,
        )
        .unwrap();
    let pass = store.open_pass(&mission.id, &manual(), 2).unwrap().unwrap();
    let open_turn = store
        .prepare_opening(&pass.id, "ses_m", "start", 3)
        .unwrap();
    store.confirm_turn(&open_turn.message, 3).unwrap();

    // Pause on stop_1, then resume_with_message records the user's message as the owed turn.
    store
        .pause(&pass.id, PauseReason::WaitingInput, Some("stop_1"), 4)
        .unwrap();
    let (resumed, via_turn) = store
        .resume_with_message(&pass.id, Some("ses_m"), Some("stop_1"), "Use option B", 5)
        .unwrap();
    assert_eq!(resumed.status, Status::Running);
    assert!(via_turn);
    let saved = store.turn(&pass.id, "stop_1").unwrap().unwrap();
    assert_eq!(saved.text, "Use option B");
    assert!(saved.sent.is_none());

    // Replacing an unsent turn updates its text cleanly.
    store.pause(&pass.id, PauseReason::User, None, 6).unwrap();
    let (_, via_turn_2) = store
        .resume_with_message(&pass.id, Some("ses_m"), Some("stop_1"), "Use option C", 7)
        .unwrap();
    assert!(via_turn_2);
    assert_eq!(
        store.turn(&pass.id, "stop_1").unwrap().unwrap().text,
        "Use option C"
    );

    // Once sent, resume_with_message reports via_turn = false, clears pending halt, and leaves the
    // pass paused so the server queues a direct prompt first before committing resume.
    store.confirm_turn(&saved.message, 8).unwrap();
    store
        .pause_and_halt(&pass.id, PauseReason::User, true, 9)
        .unwrap();
    let stamp_before = store.pass_pause_stamp(&pass.id).unwrap();
    assert_eq!(stamp_before, Some((Some(PauseReason::User), Some(9))));
    // Editing Mission metadata while paused bumps revision without changing the pause stamp.
    store
        .edit(
            &mission.id,
            None,
            &Edit {
                title: Some("Workflow edited".into()),
                ..Default::default()
            },
            9,
        )
        .unwrap();
    assert_eq!(store.pass_pause_stamp(&pass.id).unwrap(), stamp_before);
    assert_eq!(store.halts().unwrap().len(), 1);
    let (still_paused, via_turn_3) = store
        .resume_with_message(&pass.id, Some("ses_m"), Some("stop_1"), "Follow up", 10)
        .unwrap();
    assert!(!via_turn_3);
    assert_eq!(still_paused.status, Status::Paused);
    assert!(store.halts().unwrap().is_empty());

    // Inverse: when another Mission owns the shared conversation (!at_work), resume_with_message
    // refuses with Conflict rather than leaking the prompt into the other Mission's conversation.
    let other = store
        .create(
            &NewMission {
                project: "prj".into(),
                title: "Other".into(),
                objective: "Run".into(),
                playbook: "custom".into(),
                directory: "/repo".into(),
                session: Some("ses_m".into()),
                ..Default::default()
            },
            10,
        )
        .unwrap();
    let other_pass = store.open_pass(&other.id, &manual(), 11).unwrap().unwrap();
    store
        .prepare_opening(&other_pass.id, "ses_m", "stop_other", 11)
        .unwrap();
    assert!(matches!(
        store.resume_with_message(&pass.id, Some("ses_m"), Some("stop_1"), "Do not leak", 12),
        Err(Error::Conflict(_))
    ));
    assert_eq!(store.mission(&mission.id).unwrap().status, Status::Paused);

    // Finish pass 1, then start pass 2 with a rerun note: opening keeps both continuation guidance and note.
    store
        .close_pass(
            &pass.id,
            PassOutcome::Completed,
            "Done",
            Status::Completed,
            11,
        )
        .unwrap();
    let pass2 = store
        .open_pass_with_note(
            &mission.id,
            &manual(),
            Some("[Rerun task Build (build)] Re-verify on Linux".into()),
            12,
        )
        .unwrap()
        .unwrap();
    let text = opening(&store.mission(&mission.id).unwrap(), &pass2);
    assert!(text.contains("It ran before, and its plan keeps the earlier results"));
    assert!(text.contains("[Rerun task Build (build)] Re-verify on Linux"));
}
