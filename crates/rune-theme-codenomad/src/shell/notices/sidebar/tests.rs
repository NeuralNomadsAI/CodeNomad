use super::*;
use crate::{layout, tokens};
use rune::{Env, Runtime, col};

#[test]
fn hover_actions_leave_nested_session_expander_clickable() {
    #[derive(Default)]
    struct App {
        hover: bool,
        hit: Option<&'static str>,
    }
    let mut rt = Runtime::new(
        App::default(),
        |s, cx| {
            layout::render(cx, |_| {
                let expand = row_expander(
                    "expand",
                    false,
                    None,
                    "Expand",
                    "Expand",
                    None,
                    |s: &mut App, _| s.hit = Some("expand"),
                );
                let actions =
                    ["rename", "copy", "reload", "archive", "delete", "favorite"].map(|key| {
                        row_action(
                            key,
                            &crate::icons::COPY,
                            key,
                            false,
                            RowActionTone::Default,
                            move |s: &mut App, _| s.hit = Some(key),
                        )
                    });
                col().w_full().h_full().child(
                    session_row(
                        "session",
                        "Alpha",
                        false,
                        s.hover,
                        false,
                        true,
                        true,
                        false,
                        SessionRowSlots {
                            depth: 5,
                            expander: Some(expand),
                            inline_actions: actions.into(),
                            ..Default::default()
                        },
                        |s: &mut App, _| s.hit = Some("session"),
                    )
                    .on_hover_change(|s: &mut App, inside, _| s.hover = inside),
                )
            })
        },
        (crate::shell::PANEL_MIN[0], 100.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let (x, y) = rt.find("expand").unwrap();
    rt.pointer_move(x, y);
    rt.frame(0.016);
    rt.frame(0.016);
    assert!(rt.state.hover);
    for (key, (x, y)) in [("expand", (x, y)), ("rename", rt.find("rename").unwrap())] {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert_eq!(rt.state.hit, Some(key));
    }
}

#[test]
fn select_all_exposes_none_partial_and_all() {
    use SelectAllState::*;
    let mut rt = Runtime::new(
        SelectAllState::None,
        |state, cx| {
            layout::render(cx, |_| {
                select_all_button(
                    "all",
                    *state,
                    false,
                    "Select all sessions",
                    "Select all",
                    |state: &mut SelectAllState, _| *state = if *state == All { None } else { All },
                )
            })
        },
        (100.0, 80.0),
        Env::new(false, 1.0),
    );
    for (state, native_state, checked) in [
        (None, "unchecked", "false"),
        (Partial, "mixed", "mixed"),
        (All, "checked", "true"),
    ] {
        rt.update(|s, _| *s = state);
        rt.frame(0.016);
        let native = rt.accessibility_json();
        let checkbox = native["children"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["key"] == "all")
            .unwrap();
        assert_eq!(checkbox["role"], "check-box");
        assert!(
            checkbox["states"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s == native_state)
        );
        let web: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
        let button = web
            .iter()
            .find(|e| e["t"] == "Select all sessions")
            .unwrap();
        assert_eq!(button["c"], checked);
    }
    let (x, y) = rt.find("all").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    assert_eq!(rt.state, None);
    rt.update(|_, tx| tx.focus("all", true));
    rt.frame(0.016);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    rt.frame(0.016);
    assert_eq!(rt.state, All);
}

#[test]
fn ba54_session_row_tooltip_shows_only_when_truncated_and_search_controls_match_solid() {
    let mut rt = Runtime::new(
        rune::edit::TextEdit::new(""),
        |edit, _| {
            layout::with_appearance(true, || {
                let mut overlays = Vec::new();
                let sort_labels = vec!["Activity".to_owned(), "Name".to_owned()];
                col()
                    .w(240.0)
                    .child(
                        search_toggle(
                            "Filter",
                            "Open filters",
                            true,
                            false,
                            |_: &mut rune::edit::TextEdit| {},
                        )
                        .key("toggle-open"),
                    )
                    .child(
                        search_toggle(
                            "Filter",
                            "Open filters",
                            false,
                            false,
                            |_: &mut rune::edit::TextEdit| {},
                        )
                        .key("toggle-closed"),
                    )
                    .child(
                        crate::search_field::SearchField::boxed(
                            crate::layout::hinted_field(edit, "Filter sessions..."),
                            "session-search",
                        )
                        .build(),
                    )
                    .child(filter_select(
                        "sort",
                        &sort_labels,
                        Some("Activity"),
                        "Sort",
                        180.0,
                        180.0,
                        false,
                        |_: &mut rune::edit::TextEdit| {},
                        |_: &mut rune::edit::TextEdit| {},
                        |_: &mut rune::edit::TextEdit, _, _| {},
                        &mut overlays,
                    ))
                    .child(session_row(
                        "row-short".into(),
                        "Short",
                        false,
                        true,
                        false,
                        false,
                        false,
                        false,
                        SessionRowSlots::default(),
                        |_: &mut rune::edit::TextEdit, _| {},
                    ))
                    .child(session_row(
                        "row-long".into(),
                        "Very long session title that definitely overflows the narrow 240px sidebar width",
                        false,
                        true,
                        false,
                        false,
                        false,
                        true,
                        SessionRowSlots::default(),
                        |_: &mut rune::edit::TextEdit, _| {},
                    ))
            })
        },
        (260.0, 320.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    let t = tokens(true);

    // Active blue icon-toggle fill when search/filters mode is open.
    let open_btn = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("toggle-open"))
        .expect("open search toggle");
    let closed_btn = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("toggle-closed"))
        .expect("closed search toggle");
    assert_eq!(
        open_btn.fill,
        t.color("icon-toggle-active-bg"),
        "open search toggle must paint active blue icon-toggle fill"
    );
    assert_eq!(
        closed_btn.fill.a, 0.0,
        "closed search toggle must stay transparent at rest"
    );

    // Embedded search icon inside the native TextInput box.
    let search_box = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("session-search"))
        .expect("search input box");
    let search_icon = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("session-search-icon"))
        .expect("embedded search icon");
    let search_field = elements
        .iter()
        .find(|el| el.path.ends_with("/session-search/value/input"))
        .expect("search text input");
    assert!(
        search_icon.rect[0] >= search_box.rect[0]
            && search_icon.rect[0] + search_icon.rect[2] <= search_field.rect[0] + 1.0,
        "search icon must sit inside search box before input: box={:?} icon={:?} field={:?}",
        search_box.rect,
        search_icon.rect,
        search_field.rect
    );

    // Filter selector trigger height is 33px.
    let sort_trigger = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("sort-trigger"))
        .expect("sort filter trigger");
    assert!(
        (sort_trigger.rect[3] - 33.0).abs() <= 0.5,
        "sidebar filter selector height must be 33px, got {:?}",
        sort_trigger.rect
    );

    // Tooltip appears only on truncated session titles, never on untruncated titles.
    let short_btn = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("row-short"))
        .expect("short session button");
    let long_btn = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("row-long"))
        .expect("long session button");
    assert_eq!(
        short_btn.help, None,
        "short row button must not set unconditional tooltip"
    );
    assert_eq!(
        long_btn.help, None,
        "long row button must not set unconditional tooltip"
    );
    let short_text = elements
        .iter()
        .find(|el| el.text.as_deref() == Some("Short"))
        .expect("short title text");
    let long_text = elements
        .iter()
        .find(|el| {
            el.text
                .as_deref()
                .is_some_and(|s| s.starts_with("Very long session title"))
        })
        .expect("long title text");
    assert!(!short_text.text_cut, "short title should not truncate");
    assert!(long_text.text_cut, "long title should truncate at 240px");
    assert!(
        long_text
            .help
            .as_deref()
            .is_some_and(|h| h.starts_with("Very long session title")),
        "truncated session title must expose tooltip: {:?}",
        long_text.help
    );
}
