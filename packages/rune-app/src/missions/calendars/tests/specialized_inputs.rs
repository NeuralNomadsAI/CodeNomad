use super::{cron_shortcut::CronShortcut, *};
use crate::missions::one_time::Mode;

fn find_node<'a>(
    tree: &'a rune::rune_json::Value,
    key: &str,
) -> Option<&'a rune::rune_json::Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_node(child, key))
}

fn has_state(node: &rune::rune_json::Value, state: &str) -> bool {
    node["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|s| s == state))
}

#[test]
fn cron_shortcut_date_time_and_month_day_expose_invalid_state_and_preserve_drafts() {
    let mut panel = test_panel("http://127.0.0.1:1/");
    panel.one_time.prefs_loaded = true;
    panel.open_create_mission();
    panel.schedule_new_mission();

    let mut rt = Runtime::new(
        (panel, TextEdit::new("")),
        |state, _| {
            crate::strings::with_locale("en", || {
                panel_view(&state.0, |s: &mut (Panel, TextEdit)| {
                    (Some(&mut s.0), &mut s.1)
                })
            })
        },
        (460.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Daily mode starts with valid "09:00".
    let tree = rt.accessibility_json();
    let time_in = find_node(
        find_node(&tree, "mission-calendar-criterion-time-0").expect("time field"),
        "input",
    )
    .expect("time inner input");
    assert!(!has_state(time_in, "invalid"), "{time_in}");

    // Invalid time marks aria-invalid while preserving typed text and timezone.
    rt.update(|state, _| {
        let Some(Mode::Create(draft)) = &mut state.0.one_time.mode else {
            panic!("expected create draft");
        };
        let row = &mut draft.calendar.as_mut().unwrap().schedule.criteria[0];
        row.secondary = TextEdit::new("Europe/Paris");
        row.shortcut_time = TextEdit::new("25:99");
        row.apply_shortcut_time();
    });
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    let time_in = find_node(
        find_node(&tree, "mission-calendar-criterion-time-0").unwrap(),
        "input",
    )
    .unwrap();
    assert!(has_state(time_in, "invalid"), "{time_in}");
    let Some(Mode::Create(draft)) = &rt.state.0.one_time.mode else {
        panic!("expected create draft");
    };
    let row = &draft.calendar.as_ref().unwrap().schedule.criteria[0];
    assert_eq!(row.shortcut_time.text, "25:99");
    assert_eq!(row.secondary.text, "Europe/Paris");

    // Monthly mode: valid day 15 -> not invalid; out-of-bounds "32" -> invalid & preserved.
    rt.update(|state, _| {
        let Some(Mode::Create(draft)) = &mut state.0.one_time.mode else {
            panic!("expected create draft");
        };
        let row = &mut draft.calendar.as_mut().unwrap().schedule.criteria[0];
        row.select_cron_shortcut(CronShortcut::Monthly);
        row.shortcut_month_day = TextEdit::new("15");
        row.apply_shortcut_month_day();
    });
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    let day_in = find_node(
        find_node(&tree, "mission-calendar-criterion-month-day-0").expect("month-day field"),
        "input",
    )
    .expect("month-day inner input");
    assert!(!has_state(day_in, "invalid"), "{day_in}");

    rt.update(|state, _| {
        let Some(Mode::Create(draft)) = &mut state.0.one_time.mode else {
            panic!("expected create draft");
        };
        let row = &mut draft.calendar.as_mut().unwrap().schedule.criteria[0];
        row.shortcut_month_day = TextEdit::new("32");
        row.apply_shortcut_month_day();
    });
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    let day_in = find_node(
        find_node(&tree, "mission-calendar-criterion-month-day-0").unwrap(),
        "input",
    )
    .unwrap();
    assert!(has_state(day_in, "invalid"), "{day_in}");
    let Some(Mode::Create(draft)) = &rt.state.0.one_time.mode else {
        panic!("expected create draft");
    };
    assert_eq!(
        draft.calendar.as_ref().unwrap().schedule.criteria[0]
            .shortcut_month_day
            .text,
        "32"
    );

    // Once mode: valid date -> not invalid; impossible date "2026-02-30" -> invalid & preserved.
    rt.update(|state, _| {
        let Some(Mode::Create(draft)) = &mut state.0.one_time.mode else {
            panic!("expected create draft");
        };
        let row = &mut draft.calendar.as_mut().unwrap().schedule.criteria[0];
        row.select_cron_shortcut(CronShortcut::Once);
        row.shortcut_date = TextEdit::new("2026-12-24");
    });
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    let date_in = find_node(
        find_node(&tree, "mission-calendar-criterion-date-0").expect("date field"),
        "input",
    )
    .expect("date inner input");
    assert!(!has_state(date_in, "invalid"), "{date_in}");

    rt.update(|state, _| {
        let Some(Mode::Create(draft)) = &mut state.0.one_time.mode else {
            panic!("expected create draft");
        };
        let row = &mut draft.calendar.as_mut().unwrap().schedule.criteria[0];
        row.shortcut_date = TextEdit::new("2026-02-30");
    });
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    let date_in = find_node(
        find_node(&tree, "mission-calendar-criterion-date-0").unwrap(),
        "input",
    )
    .unwrap();
    assert!(has_state(date_in, "invalid"), "{date_in}");
    let Some(Mode::Create(draft)) = &rt.state.0.one_time.mode else {
        panic!("expected create draft");
    };
    assert_eq!(
        draft.calendar.as_ref().unwrap().schedule.criteria[0]
            .shortcut_date
            .text,
        "2026-02-30"
    );
}
