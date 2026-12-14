use super::badges::status_colors;
use super::*;
use crate::{
    Space, TextRole,
    layout::{self, Layout},
    shell::notices::sidebar::row_expander,
    tokens,
};
use rune::{col, row};

#[test]
fn playbook_button_announces_the_visible_scenario() {
    let mut rt = rune::Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                playbook_chip::<()>("Débogage", "Scénario", |_, _| {})
            })
        },
        (320.0, 100.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let button = rt
        .elements()
        .into_iter()
        .find(|e| e.role == "button")
        .unwrap();
    assert_eq!(button.label.as_deref(), Some("Débogage"));
}

#[test]
fn mission_status_tones_resolve_in_both_appearances() {
    let tones = [
        StatusTone::Running,
        StatusTone::Prepared,
        StatusTone::Paused,
        StatusTone::Completed,
        StatusTone::Failed,
        StatusTone::Blocked,
        StatusTone::Stopped,
        StatusTone::Neutral,
        StatusTone::Idle,
    ];
    for is_dark in [false, true] {
        layout::with_appearance(is_dark, || {
            for tone in tones {
                let (bg, fg) = status_colors(tone, is_dark);
                assert!(bg.a > 0.0);
                assert!(fg.a > 0.0);
                let _ = status_badge("Active", tone);
            }
            let _ = callout("Status", CalloutTone::Info, "status");
            let _ = callout("Warn", CalloutTone::Warning, "status");
            let _ = callout("Err", CalloutTone::Danger, "alert");
            let _ = empty_state("No missions yet", Some("Detail"));
        });
    }
}

#[test]
fn mission_row_measures_37px_without_duplicate_status_pill_for_short_and_long_titles() {
    use rune::{Env, Runtime};

    const LONG_TITLE: &str = "Livrer sous l'organisation complète avec validation multi-plateforme et rapport détaillé très long";
    let mut rt = Runtime::new(
        (),
        |_, _| {
            layout::with_appearance(true, || {
                column()
                    .child(mission_row::<()>(
                        "row-sel".into(),
                        "sel-btn".into(),
                        true,
                        None,
                        &HOURGLASS,
                        "Sync serveur Rust · dev",
                        "Waiting for scheduled run · next due tomorrow",
                        None,
                        StatusTone::Prepared,
                        None,
                        |_, _| {},
                    ))
                    .child(mission_row::<()>(
                        "row-long".into(),
                        "long-btn".into(),
                        false,
                        Some(row_expander::<()>(
                            "expand",
                            false,
                            None,
                            "Expand",
                            "Expand",
                            None,
                            |_, _| {},
                        )),
                        &FLAG,
                        LONG_TITLE,
                        "In progress",
                        None,
                        StatusTone::Running,
                        None,
                        |_, _| {},
                    ))
            })
        },
        (320.0, 400.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    for key in ["row-sel", "row-long"] {
        let row_el = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"));
        assert!(
            (row_el.rect[3] - 37.0).abs() <= 0.5,
            "{key} height must match Solid 37px, got {:?}",
            row_el.rect
        );
    }
    assert!(
        !elements.iter().any(|el| el.role == "status"),
        "selected mission row must not render a duplicate status pill"
    );
}

#[test]
fn header_band_has_no_title_heading_and_danger_toolbar_icon_is_neutral_at_rest() {
    use rune::{Env, Runtime};

    let mut rt = Runtime::new(
        (),
        |_, _| {
            layout::with_appearance(true, || {
                let bar = selection_toolbar("Actions")
                    .child(
                        toolbar_icon_button::<()>(
                            &TRASH,
                            "Delete",
                            ActionTone::Danger,
                            false,
                            false,
                            None,
                            |_, _| {},
                        )
                        .key("trash-btn"),
                    )
                    .child(
                        toolbar_menu_trigger("More")
                            .build(false, None)
                            .key("more-btn"),
                    );
                header_band(
                    "Actions",
                    toolbar_icon_button::<()>(
                        &PLUS,
                        "Create",
                        ActionTone::Neutral,
                        false,
                        false,
                        None,
                        |_, _| {},
                    )
                    .key("create-btn"),
                    toolbar_icon_button::<()>(
                        &SETTINGS,
                        "Preferences",
                        ActionTone::Neutral,
                        false,
                        false,
                        None,
                        |_, _| {},
                    )
                    .key("prefs-btn"),
                    toolbar_icon_button::<()>(
                        &REFRESH_CW,
                        "Refresh",
                        ActionTone::Neutral,
                        false,
                        false,
                        None,
                        |_, _| {},
                    )
                    .key("refresh-btn"),
                    bar,
                    None,
                )
            })
        },
        (320.0, 200.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    assert!(
        !elements.iter().any(|el| el.role == "heading"),
        "header_band must not render an extra title heading"
    );
    let create = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("create-btn"))
        .unwrap();
    let prefs = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("prefs-btn"))
        .unwrap();
    let refresh = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("refresh-btn"))
        .unwrap();
    assert!(create.rect[0] < prefs.rect[0] && prefs.rect[0] < refresh.rect[0]);
    assert!((create.rect[1] - refresh.rect[1]).abs() <= 1.0);
    assert!(
        create.rect[1] <= 12.0,
        "row 1 must sit at top of header: {:?}",
        create.rect
    );
}

#[test]
fn ba57_and_ba49_mission_row_tooltip_and_reader_layout() {
    use rune::{Env, Runtime};

    let mut rt = Runtime::new(
        (),
        |_, _| {
            layout::with_appearance(true, || {
                col()
                    .w_full()
                    .h_full()
                    .child(mission_row::<()>(
                        "row-item".into(),
                        "row-btn".into(),
                        false,
                        Some(row_expander::<()>(
                            "expand",
                            false,
                            None,
                            "Expand",
                            "Expand",
                            None,
                            |_, _| {},
                        )),
                        &FLAG,
                        "Mission alpha",
                        "In progress · today",
                        None,
                        StatusTone::Running,
                        None,
                        |_, _| {},
                    ))
                    .child(
                        reader_header(
                            "Overview",
                            None,
                            None,
                            None,
                            row().size(24.0, 24.0).key("close"),
                        )
                        .key("reader-hdr"),
                    )
                    .child(reader_column(
                        col()
                            .full_width()
                            .separate(Space::Lg)
                            .child(reader_info_row::<()>(
                                "Mission alpha · In progress",
                                false,
                                |_| {},
                            ))
                            .child(reader_section_heading("Résumé").key("hdr-summary"))
                            .child(reader_section_heading("Objectif").key("hdr-objective")),
                    ))
            })
        },
        (1200.0, 400.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    let t = tokens(true);

    // Mission row has no hover tooltip while keeping accessible description.
    let row_btn = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("row-btn"))
        .expect("mission row button");
    assert_eq!(
        row_btn.help, None,
        "mission row must not expose hover tooltip"
    );

    // Info icon sits alone below the header band and left-aligned near x=13px.
    let hdr = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("reader-hdr"))
        .expect("reader header");
    let info = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("mission-reader-info"))
        .expect("mission reader info icon");
    assert!(
        info.rect[1] >= hdr.rect[1] + hdr.rect[3],
        "info icon must sit below the header band: hdr={:?} info={:?}",
        hdr.rect,
        info.rect
    );
    assert!(
        (info.rect[0] - 13.0).abs() <= 2.0,
        "reader column must be left-aligned near ~13px (not centered at 1200px), got {:?}",
        info.rect
    );

    // Section headings use white body text.
    let summary_hdr = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("hdr-summary"))
        .expect("summary heading");
    assert_eq!(summary_hdr.text_color, Some(t.color("text-primary")));
    assert_eq!(
        summary_hdr.text_style.as_ref().map(|f| (f.size, f.weight)),
        Some((t.text(TextRole::Body).size, t.text(TextRole::Body).weight))
    );
    assert!(
        (summary_hdr.rect[0] - 13.0).abs() <= 2.0,
        "section heading must sit at ~13px left margin, got {:?}",
        summary_hdr.rect
    );
}

#[test]
fn ba77_past_runs_heading_is_regular_weight_and_rows_use_18px_stride() {
    use rune::{Env, Runtime};

    let runs = vec!["10:00 · Complete".to_owned(), "09:00 · Complete".to_owned()];
    let mut rt = Runtime::new(
        runs,
        |runs, _| {
            layout::with_appearance(true, || {
                past_runs_section("Past runs", "No past runs yet.", runs)
            })
        },
        (320.0, 200.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    let heading = elements
        .iter()
        .find(|el| el.text.as_deref() == Some("Past runs"))
        .expect("past runs heading");
    assert_eq!(
        heading.text_style.as_ref().map(|f| (f.size, f.weight)),
        Some((12.0, 400.0)),
        "Past runs heading must be 12px regular weight (400)"
    );
    let row0 = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("mission-calendar-history-0"))
        .expect("first past run row");
    let row1 = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("mission-calendar-history-1"))
        .expect("second past run row");
    let stride = row1.rect[1] - row0.rect[1];
    assert!(
        (stride - 18.0).abs() <= 0.5,
        "past run rows must advance by 18px (12px * 1.5, 0 gap), got {stride} (row0={:?} row1={:?})",
        row0.rect,
        row1.rect
    );
}

#[test]
fn mission_row_indented_shifts_nested_rows_by_14px_and_clamps_at_depth_6() {
    use rune::{Env, Runtime};

    let mut rt = Runtime::new(
        (),
        |_, _| {
            layout::with_appearance(true, || {
                column()
                    .child(mission_row_indented::<()>(
                        "row-d0".into(),
                        "btn-d0".into(),
                        0,
                        false,
                        None,
                        &FLAG,
                        "Root",
                        "Active",
                        None,
                        StatusTone::Running,
                        None,
                        |_, _| {},
                    ))
                    .child(mission_row_indented::<()>(
                        "row-d1".into(),
                        "btn-d1".into(),
                        1,
                        false,
                        None,
                        &FLAG,
                        "Child",
                        "Active",
                        None,
                        StatusTone::Running,
                        None,
                        |_, _| {},
                    ))
                    .child(mission_row_indented::<()>(
                        "row-d6".into(),
                        "btn-d6".into(),
                        6,
                        false,
                        None,
                        &FLAG,
                        "Deep",
                        "Active",
                        None,
                        StatusTone::Running,
                        None,
                        |_, _| {},
                    ))
                    .child(mission_row_indented::<()>(
                        "row-d10".into(),
                        "btn-d10".into(),
                        10,
                        false,
                        None,
                        &FLAG,
                        "Clamped",
                        "Active",
                        None,
                        StatusTone::Running,
                        None,
                        |_, _| {},
                    ))
            })
        },
        (320.0, 400.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    let find = |key: &str| {
        elements
            .iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
            .rect
    };
    let b0 = find("btn-d0");
    let b1 = find("btn-d1");
    let b6 = find("btn-d6");
    let b10 = find("btn-d10");
    assert!((b1[0] - b0[0] - 14.0).abs() <= 0.5, "d0={b0:?} d1={b1:?}");
    assert!((b6[0] - b0[0] - 84.0).abs() <= 0.5, "d0={b0:?} d6={b6:?}");
    assert!((b10[0] - b6[0]).abs() <= 0.5, "d6={b6:?} d10={b10:?}");
    assert!((find("row-d1")[3] - 37.0).abs() <= 0.5);
}

#[test]
fn unseen_task_mark_aligns_vertically_with_status_icon_and_rail() {
    use rune::{Env, Runtime};

    let rail = RowRail {
        width: MISSION_GRAPH_WIDTH,
        lanes: vec![],
        horizontal_from: Some(FIRST_LANE),
        omitted_up: false,
        omitted_down: false,
    };
    let mut rt = Runtime::new(
        rail,
        |rail, _| {
            layout::with_appearance(true, || {
                column()
                    .child(task_row::<RowRail>(
                        "row-seen".into(),
                        "sel-seen".into(),
                        false,
                        false,
                        &CHECK,
                        StatusTone::Idle,
                        "Completed seen",
                        "Done",
                        Some(task_rail_gutter("rail-seen".into(), rail, false)),
                        None,
                        |_, _| {},
                    ))
                    .child(task_row::<RowRail>(
                        "row-unseen".into(),
                        "sel-unseen".into(),
                        false,
                        false,
                        &CHECK,
                        StatusTone::Idle,
                        "Completed unseen",
                        "Done",
                        Some(task_rail_gutter("rail-unseen".into(), rail, false)),
                        Some(unseen_task_mark::<RowRail>(
                            "mark-unseen".into(),
                            "Mark as read",
                            |_, _| {},
                        )),
                        |_, _| {},
                    ))
            })
        },
        (320.0, 200.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    let find = |key: &str| {
        elements
            .iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
            .rect
    };
    let row_unseen = find("row-unseen");
    let mark = find("mark-unseen");
    let sel_seen = find("sel-seen");
    let mark_center_y = mark[1] + mark[3] * 0.5;
    let expected_center_y = row_unseen[1] + ROW_ANCHOR_Y;
    assert!(
        (mark_center_y - expected_center_y).abs() <= 1.0,
        "unseen checkmark must align vertically with ROW_ANCHOR_Y: mark={mark:?} row={row_unseen:?}"
    );
    assert!(
        (mark[0] - sel_seen[0]).abs() <= 0.5,
        "unseen checkmark must align horizontally with status icon slot: mark={mark:?} sel_seen={sel_seen:?}"
    );
}

#[test]
fn toolbar_menu_trigger_respects_touch_mode_and_header_band_wraps_narrow() {
    use crate::search_field::{FieldSize, SearchField};
    use rune::{Env, Runtime, edit::TextEdit};

    let measure_trigger = |touch: bool| {
        let mut rt = Runtime::new(
            touch,
            |&touch, _| {
                layout::with_appearance(true, || {
                    layout::with_touch_controls(touch, || {
                        let trigger = toolbar_menu_trigger("More")
                            .build(false, None)
                            .key("more-btn");
                        row().center_y().child(trigger)
                    })
                })
            },
            (200.0, 80.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("more-btn"))
            .expect("more button")
            .rect
    };
    let desktop = measure_trigger(false);
    let touch = measure_trigger(true);
    assert!(
        touch[2] > desktop[2] && touch[3] > desktop[3],
        "touch mode must enlarge toolbar_menu_trigger: desktop={desktop:?} touch={touch:?}"
    );

    let measure_header = |width: f32| {
        let mut rt = Runtime::new(
            TextEdit::new(""),
            |edit, _| {
                layout::with_appearance(true, || {
                    let search = SearchField::boxed(
                        layout::hinted_field(edit, "Search").on_edit(|s: &mut TextEdit| s),
                        "missions-search",
                    )
                    .field_size(FieldSize::Compact)
                    .build();
                    let header = header_band(
                        "Actions",
                        toolbar_icon_button::<TextEdit>(
                            &PLUS,
                            "Create",
                            ActionTone::Neutral,
                            false,
                            false,
                            None,
                            |_, _| {},
                        ),
                        toolbar_icon_button::<TextEdit>(
                            &SETTINGS,
                            "Preferences",
                            ActionTone::Neutral,
                            false,
                            false,
                            None,
                            |_, _| {},
                        ),
                        toolbar_icon_button::<TextEdit>(
                            &REFRESH_CW,
                            "Refresh",
                            ActionTone::Neutral,
                            false,
                            false,
                            None,
                            |_, _| {},
                        ),
                        idle_action_bar::<TextEdit>(
                            "Actions", "Start", "Stop", "Overview", "Open", "Delete", "More",
                        ),
                        Some(search),
                    );
                    col().child(header)
                })
            },
            (width, 160.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let els = rt.elements();
        let more = els
            .iter()
            .find(|el| el.key.as_deref() == Some("mission-toolbar-more"))
            .expect("more button")
            .rect;
        let search = els
            .iter()
            .find(|el| el.key.as_deref() == Some("missions-search"))
            .expect("search input")
            .rect;
        (more, search)
    };

    let (more_260, search_260) = measure_header(260.0);
    assert!(
        (search_260[1] - more_260[1]).abs() <= 6.0 && search_260[0] >= more_260[0] + more_260[2],
        "260px keeps search inline to the right of toolbar: more={more_260:?} search={search_260:?}"
    );
    let (more_200, search_200) = measure_header(200.0);
    assert!(
        search_200[1] > more_200[1] + 4.0 && search_200[2] >= 120.0,
        "200px wraps search cleanly onto its own row instead of crushing it: more={more_200:?} search={search_200:?}"
    );
}
