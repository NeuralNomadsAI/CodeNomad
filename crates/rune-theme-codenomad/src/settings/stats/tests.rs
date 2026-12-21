use super::*;
use crate::layout;
use rune::rune_json::Value;
use rune::{Key, KeyEvent, Mods, col};

fn collect_roles(node: &Value, out: &mut Vec<(String, String)>) {
    if let Some(role) = node["role"].as_str() {
        let name = node["name"].as_str().unwrap_or_default().to_owned();
        out.push((role.to_owned(), name));
    }
    if let Some(children) = node["children"].as_array() {
        for child in children {
            collect_roles(child, out);
        }
    }
}

fn find_key<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    if node["key"] == key {
        return Some(node);
    }
    node["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_key(child, key))
}

#[test]
fn tool_table_exposes_accessible_roles_and_distinct_unavailable_duration() {
    let mut rt = rune::Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                tool_table(
                    "Tools",
                    [
                        "Tool".into(),
                        "Tool calls".into(),
                        "Succeeded".into(),
                        "Failed".into(),
                        "Unfinished".into(),
                        "Median duration".into(),
                    ],
                    [
                        tool_row(
                            [
                                "read".into(),
                                "2".into(),
                                "2".into(),
                                "0".into(),
                                "0".into(),
                                "0 ms".into(),
                            ],
                            None,
                            false,
                        ),
                        tool_row(
                            [
                                "edit".into(),
                                "1".into(),
                                "0".into(),
                                "1".into(),
                                "0".into(),
                                "–".into(),
                            ],
                            Some("Unavailable".into()),
                            false,
                        ),
                    ],
                )
            })
        },
        (640.0, 220.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let mut roles = Vec::new();
    collect_roles(&rt.accessibility_json(), &mut roles);
    assert!(roles.contains(&("table".into(), "Tools".into())));
    assert_eq!(
        roles
            .iter()
            .filter(|(r, _)| r == "column-header")
            .map(|(_, n)| n.as_str())
            .collect::<Vec<_>>(),
        vec![
            "Tool",
            "Tool calls",
            "Succeeded",
            "Failed",
            "Unfinished",
            "Median duration",
        ]
    );
    assert_eq!(
        roles
            .iter()
            .filter(|(r, _)| r == "row-header")
            .map(|(_, n)| n.as_str())
            .collect::<Vec<_>>(),
        vec!["read", "edit"]
    );
    let cells: Vec<&str> = roles
        .iter()
        .filter(|(r, _)| r == "cell")
        .map(|(_, n)| n.as_str())
        .collect();
    assert!(cells.contains(&"0 ms"));
    assert!(cells.contains(&"Unavailable"));
}

#[test]
fn filter_segments_require_explicit_commit_and_support_rtl() {
    #[derive(Default)]
    struct State {
        selected: usize,
        commits: Vec<usize>,
    }
    const OPTIONS: [&str; 3] = ["None", "Summary", "Detail"];
    let mut rt = rune::Runtime::new(
        State::default(),
        |s, cx| {
            layout::render(cx, |_| {
                filter_segments(
                    "stats-tools",
                    "Tools",
                    &OPTIONS,
                    Some(s.selected),
                    false,
                    "he",
                    |s: &mut State, index| {
                        s.selected = index;
                        s.commits.push(index);
                    },
                )
            })
        },
        (420.0, 80.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    let mut roles = Vec::new();
    collect_roles(&tree, &mut roles);
    assert!(roles.contains(&("radio-group".into(), "Tools".into())));
    assert_eq!(roles.iter().filter(|(r, _)| r == "radio-button").count(), 3);

    // Clicking commits the chosen segment.
    rt.click("stats-tools-2");
    rt.frame(0.02);
    assert_eq!(rt.state.selected, 2);
    assert_eq!(rt.state.commits, vec![2]);

    // Arrow navigation in RTL moves focus without auto-committing; Enter commits.
    rt.update(|_, tx| tx.focus("stats-tools-2", true));
    rt.frame(0.02);
    let right = KeyEvent {
        key: Key::Right,
        mods: Mods::default(),
    };
    rt.key(right.clone());
    rt.key_up(right);
    rt.frame(0.02);
    assert_eq!(rt.state.commits, vec![2]);
    let enter = KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    };
    rt.key(enter.clone());
    rt.key_up(enter);
    rt.frame(0.02);
    assert_eq!(rt.state.commits, vec![2, 1]);
}

#[test]
fn period_navigation_and_stacked_tables_render_in_narrow_viewport() {
    #[derive(Default)]
    struct State {
        prev: usize,
        next: usize,
        latest: usize,
    }
    let mut rt = rune::Runtime::new(
        State::default(),
        |_, cx| {
            layout::render(cx, |_| {
                crate::settings::with_stacked(true, || {
                    col()
                        .full_width()
                        .child(period_controls(
                            "Period",
                            caption("7 days"),
                            [
                                previous_period("Previous period", false, |s: &mut State, _| {
                                    s.prev += 1;
                                }),
                                next_period("Next period", true, |s: &mut State, _| {
                                    s.next += 1;
                                }),
                                latest_period("Latest", false, |s: &mut State, _| {
                                    s.latest += 1;
                                }),
                            ],
                        ))
                        .child(tool_table(
                            "Tools",
                            [
                                "Tool".into(),
                                "Calls".into(),
                                "Succeeded".into(),
                                "Failed".into(),
                                "Unfinished".into(),
                                "Median".into(),
                            ],
                            [tool_row(
                                [
                                    "bash".into(),
                                    "4".into(),
                                    "4".into(),
                                    "0".into(),
                                    "0".into(),
                                    "12 ms".into(),
                                ],
                                None,
                                false,
                            )],
                        ))
                })
            })
        },
        (320.0, 320.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    assert!(find_key(&tree, "stats-period-prev").is_some());
    assert!(find_key(&tree, "stats-period-next").is_some());
    assert!(find_key(&tree, "stats-period-latest").is_some());
    let mut roles = Vec::new();
    collect_roles(&tree, &mut roles);
    assert!(roles.contains(&("table".into(), "Tools".into())));

    rt.click("stats-period-prev");
    rt.click("stats-period-next");
    rt.click("stats-period-latest");
    rt.frame(0.02);
    assert_eq!(rt.state.prev, 1);
    assert_eq!(rt.state.next, 0);
    assert_eq!(rt.state.latest, 1);
}

#[test]
fn list_footer_exposes_group_role_and_respects_disabled_actions() {
    #[derive(Default)]
    struct State {
        first: usize,
        last: usize,
    }
    let mut rt = rune::Runtime::new(
        State::default(),
        |_, cx| {
            layout::render(cx, |_| {
                list_footer(
                    "stats-models-pagination",
                    "By model",
                    "Showing 1–25 of 2,000".into(),
                    [
                        list_action("stats-models-first", "First", true, |s: &mut State, _| {
                            s.first += 1;
                        }),
                        list_action("stats-models-last", "Last", false, |s: &mut State, _| {
                            s.last += 1;
                        }),
                    ],
                )
            })
        },
        (480.0, 120.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    let footer = find_key(&tree, "stats-models-pagination").expect("pagination footer");
    assert_eq!(footer["role"], "group");
    assert_eq!(footer["name"], "By model");

    rt.click("stats-models-first");
    rt.click("stats-models-last");
    rt.frame(0.02);
    assert_eq!(rt.state.first, 0);
    assert_eq!(rt.state.last, 1);
}
