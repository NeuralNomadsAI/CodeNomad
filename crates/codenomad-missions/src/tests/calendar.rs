use super::*;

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

    // Still running at the next dates: they wait for its end, then count once.
    assert!(store.due(5 * HOUR).unwrap().is_empty());
    assert_eq!(store.tick(&third, changed(3), 5 * HOUR).unwrap(), None);
    store
        .close_pass(&pass.id, PassOutcome::Failed, "", Status::Failed, 5 * HOUR)
        .unwrap();
    assert_eq!(store.mission(&mission.id).unwrap().status, Status::Idle);
    let late = due(&store, 5 * HOUR);
    assert_eq!(late.due, Some(4 * HOUR));
    let seen = vec![json!(3)];
    store
        .tick(&late, Look::Unchanged { seen }, 5 * HOUR)
        .unwrap();
    assert!(store.due(5 * HOUR).unwrap().is_empty());

    // Suspended for days: nothing is due, then only the next date.
    store.suspend(&mission.id, true, 5 * HOUR).unwrap();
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
