use super::super::{
    tests::{find_key, page, panel, summary},
    *,
};

#[test]
fn collapsed_selected_mission_keeps_calendar_editor_feedback_and_action_callouts_visible() {
    use crate::missions::panel_body;
    use codenomad_client::missions::CalendarView;
    use rune::{Env, Runtime};
    use rune_theme_codenomad::missions::{self as mtheme, CalloutTone};
    use serde_json::json;

    struct Harness {
        panel: Panel,
        fallback: TextEdit,
        show_action_callout: bool,
    }

    let mut state = panel();
    state.visible = true;
    state.supported = Some(true);
    let mut row = summary("msn-cal", "Nightly sweep");
    row.task_count = Some(2);
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page("project", "first", 0, 1, vec![row]),
    ));
    let cal: CalendarView = serde_json::from_value(json!({
        "id": "cal-1",
        "title": "Nightly sweep",
        "paused": false,
        "missionID": "msn-cal",
        "mission": {"title": "Nightly sweep", "objective": "Run nightly sweep"},
        "last": {
            "at": 1700000000000u64,
            "launches": 3,
            "missionID": "msn-cal",
            "outcome": "idle",
            "status": "completed",
            "history": []
        },
        "rules": [{
            "automationID": "aut-1",
            "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC"},
            "tz": "UTC",
            "nextDueAt": 1900000000000u64,
            "runCount": 3
        }]
    }))
    .unwrap();
    state.calendars.fixture_set_entries(vec![cal]);
    state.select("msn-cal");
    assert!(!state.is_mission_expanded("msn-cal"));

    let mut rt = Runtime::new(
        Harness {
            panel: state,
            fallback: TextEdit::new(""),
            show_action_callout: false,
        },
        |h, _| {
            crate::strings::with_locale("en", || {
                let actions = h.show_action_callout.then(|| {
                    mtheme::callout("Follow-up needed", CalloutTone::Danger, "alert")
                        .key("mission-collapsed-action-callout")
                });
                panel_body(
                    &h.panel,
                    |h: &mut Harness| (Some(&mut h.panel), &mut h.fallback),
                    actions,
                    None,
                    false,
                    |_, _| {},
                )
            })
        },
        (420.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Idle collapsed selection mounts no empty detail shell.
    assert!(rt.find("mission-detail").is_none());
    assert!(rt.find("mission-calendar-detail").is_none());

    // Live lifecycle/briefing action callouts render beneath the collapsed row without expanding facts.
    rt.update(|h, tx| {
        h.show_action_callout = true;
        tx.instant();
    });
    rt.frame(0.02);
    assert!(rt.find("mission-collapsed-action-callout").is_some());
    assert!(rt.find("mission-calendar-launch").is_none());

    // Calendar mutation feedback renders beneath the collapsed row without expanding schedule facts.
    rt.update(|h, tx| {
        h.show_action_callout = false;
        h.panel.calendars.feedback = Some("missions.control.mutation.conflict");
        tx.instant();
    });
    rt.frame(0.04);
    assert!(rt.find("mission-calendar-feedback").is_some());
    assert!(rt.find("mission-calendar-launch").is_none());

    // Opening the calendar editor expands the row; collapsing via chevron keeps the editor usable.
    rt.update(|h, tx| {
        h.panel.calendars.feedback = None;
        h.panel.open_calendar_editor("cal-1");
        tx.instant();
    });
    rt.frame(0.06);
    assert!(rt.state.panel.is_mission_expanded("msn-cal"));
    assert!(rt.find("mission-calendar-launch").is_some());
    assert!(rt.find("mission-calendar-editor").is_some());

    let (ex, ey) = rt.find("mission-row-expand-msn-cal").unwrap();
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(0.08);
    assert!(!rt.state.panel.is_mission_expanded("msn-cal"));
    assert!(
        rt.find("mission-calendar-launch").is_none(),
        "collapsing the row hides schedule facts"
    );
    assert!(
        rt.find("mission-calendar-editor").is_some(),
        "open calendar editor must stay visible when its selected row is collapsed"
    );

    // Cancelling the visible editor unlocks the toolbar and removes the collapsed shell.
    let (cx, cy) = rt
        .find("mission-calendar-cancel")
        .expect("cancel button remains reachable");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.10);
    assert!(rt.state.panel.calendars.editor.is_none());
    assert!(rt.find("mission-calendar-editor").is_none());
    assert!(rt.find("mission-detail").is_none());
    let (create_x, create_y) = rt.find("missions-create").expect("create button");
    rt.pointer_down(create_x, create_y);
    rt.pointer_up(create_x, create_y);
    rt.frame(0.12);
    assert!(
        rt.state.panel.one_time.is_open(),
        "closing the calendar editor must unlock the panel toolbar"
    );
}

#[test]
fn collapsing_parent_of_selected_sub_mission_keeps_open_calendar_editor_accessible() {
    use crate::missions::panel as view;
    use codenomad_client::missions::CalendarView;
    use rune::{Env, Runtime};
    use serde_json::json;

    let mut state = panel();
    state.visible = true;
    state.supported = Some(true);
    let mut parent = summary("msn-root", "Parent Mission");
    parent.task_count = Some(1);
    let mut child = summary("msn-sub", "Scheduled Sub-Mission");
    child.parent_id = Some("msn-root".into());
    child.root_id = Some("msn-root".into());
    child.task_count = Some(0);
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page("project", "first", 0, 2, vec![parent, child]),
    ));
    let cal: CalendarView = serde_json::from_value(json!({
        "id": "cal-sub",
        "title": "Scheduled Sub-Mission",
        "paused": false,
        "missionID": "msn-sub",
        "mission": {"title": "Scheduled Sub-Mission", "objective": "Run child"},
        "last": {
            "at": 1700000000000u64,
            "launches": 1,
            "missionID": "msn-sub",
            "outcome": "idle",
            "status": "completed",
            "history": []
        },
        "rules": [{
            "automationID": "aut-sub",
            "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC"},
            "tz": "UTC",
            "nextDueAt": 1900000000000u64,
            "runCount": 1
        }]
    }))
    .unwrap();
    state.calendars.fixture_set_entries(vec![cal]);
    state.select("msn-sub");
    state.open_calendar_editor("cal-sub");

    let mut rt = Runtime::new(
        (state, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (420.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.find("mission-row-msn-sub").is_some());
    assert!(rt.find("mission-calendar-editor").is_some());

    // Collapsing the parent hides the child row, yet the open calendar editor remains reachable.
    let (px, py) = rt.find("mission-row-expand-msn-root").unwrap();
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(0.02);
    assert!(!rt.state.0.is_mission_expanded("msn-root"));
    assert!(rt.find("mission-row-msn-sub").is_none());
    assert!(
        rt.find("mission-calendar-editor").is_some(),
        "collapsing an ancestor must not strand an open calendar editor"
    );

    let (cx, cy) = rt.find("mission-calendar-cancel").unwrap();
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.04);
    assert!(rt.state.0.calendars.editor.is_none());
    assert!(rt.find("mission-calendar-editor").is_none());
}

#[test]
fn search_no_match_tooltips_calendar_retry_and_briefs_locking_work() {
    use crate::missions::{
        briefs::{Editor as BriefEditor, Mode as BriefMode},
        panel as view,
    };
    use rune::{Env, Runtime};

    let mut state = panel();
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page(
            "project",
            "v1",
            0,
            1,
            vec![summary("a", "Alpha Mission With Very Long Title")],
        ),
    ));
    state.select("a");
    state.filter = TextEdit::new("unmatched-query");

    let mut rt = Runtime::new(
        (state, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (360.0, 600.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(
        rt.find("mission-row-a").is_none(),
        "unmatched selected mission must not hide noMatch state"
    );
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("No matching mission"),
        "active search with no matches must render noMatch even with a selection"
    );

    // Clearing the filter restores the row with a hover tooltip carrying the full title.
    rt.update(|s, _| s.0.filter = TextEdit::new(""));
    rt.frame(0.02);
    let row_el = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("mission-row-a"))
        .expect("mission row");
    assert_eq!(
        row_el.help.as_deref(),
        Some("Alpha Mission With Very Long Title")
    );

    // Concurrent failures share a single retry action.
    rt.update(|s, _| {
        s.0.calendars.failed = true;
        s.0.lanes[Kind::Summaries as usize].failed = true;
    });
    rt.frame(0.02);
    assert_eq!(
        rt.elements()
            .iter()
            .filter(|e| e.key.as_deref() == Some("mission-inventory-retry"))
            .count(),
        1
    );

    // Briefs open locks Create and toolbar controls consistently and participates in Escape.
    rt.update(|s, _| s.0.briefs.mode = Some(BriefMode::Choose(BriefEditor::Create)));
    rt.frame(0.02);
    assert!(rt.state.0.inline_form_open());
    let tree = rt.accessibility_json();
    let create_node = find_key(&tree, "missions-create").expect("create button");
    assert!(
        create_node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|st| st == "disabled")),
        "briefs open must lock Create button: {create_node}"
    );
    let briefs_node = find_key(&tree, "mission-brief-editor").expect("briefs card");
    assert_eq!(briefs_node["role"], "region");
    assert!(rt.find("mission-brief-cancel").is_some());
    let (cx, cy) = rt.find("mission-brief-cancel").unwrap();
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.02);
    assert!(rt.state.0.briefs.mode.is_none());

    // Pressing Escape inside Briefs dismisses it cleanly.
    rt.update(|s, _| s.0.briefs.mode = Some(BriefMode::Choose(BriefEditor::Create)));
    rt.frame(0.02);
    rt.update(|_, tx| tx.focus("mission-brief-cancel", true));
    rt.frame(0.02);
    rt.key(rune::Key::Escape.into());
    rt.frame(0.02);
    assert!(
        rt.state.0.briefs.mode.is_none(),
        "Escape must close inline Briefs card"
    );
}
