use super::*;
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Mods, Runtime, col, el};

fn find_a11y<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|c| find_a11y(c, key))
}

fn has_state(node: &Value, state: &str) -> bool {
    node["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|s| s == state))
}

fn focused_key<S: 'static>(rt: &Runtime<S>) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| e.focused)
        .and_then(|e| e.key)
}

fn send_key<S: 'static>(rt: &mut Runtime<S>, key: Key) {
    let ev = KeyEvent {
        key,
        mods: Mods::default(),
    };
    rt.key(ev.clone());
    rt.key_up(ev);
    rt.frame(1.0 / 60.0);
}

fn repeat_key<S: 'static>(rt: &mut Runtime<S>, key: Key) {
    rt.repeat_key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
}

fn click_key<S: 'static>(rt: &mut Runtime<S>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

#[test]
fn committing_segments_separates_focus_from_commit_with_rtl_home_end_and_no_double_commit() {
    struct App {
        selected: usize,
        locale: &'static str,
        commits: Vec<usize>,
    }

    let mut rt = Runtime::new(
        App {
            selected: 0,
            locale: "en",
            commits: Vec::new(),
        },
        |s, cx| {
            layout::render_with_dark(cx, true, |_| {
                col().w_full().h_full().child(
                    crate::settings::committing_segments(
                        "Mode",
                        &["First", "Second", "Third"],
                        Some(s.selected),
                        s.locale,
                        |s: &mut App, i| {
                            s.selected = i;
                            s.commits.push(i);
                        },
                    )
                    .key("commit-seg"),
                )
            })
        },
        (360.0, 100.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    rt.update(|_, tx| tx.focus("segment0", true));
    rt.frame(1.0 / 60.0);

    // Arrows and Home/End move focus only, without committing.
    send_key(&mut rt, Key::Right);
    assert_eq!(focused_key(&rt).as_deref(), Some("segment1"));
    send_key(&mut rt, Key::End);
    assert_eq!(focused_key(&rt).as_deref(), Some("segment2"));
    send_key(&mut rt, Key::Home);
    assert_eq!(focused_key(&rt).as_deref(), Some("segment0"));
    send_key(&mut rt, Key::Left);
    assert_eq!(focused_key(&rt).as_deref(), Some("segment2"));
    send_key(&mut rt, Key::Down);
    assert_eq!(focused_key(&rt).as_deref(), Some("segment0"));
    send_key(&mut rt, Key::Up);
    assert_eq!(focused_key(&rt).as_deref(), Some("segment2"));
    assert!(rt.state.commits.is_empty());

    // Enter, Space, and pointer click each commit once; repeats do not double-commit.
    send_key(&mut rt, Key::Enter);
    repeat_key(&mut rt, Key::Enter);
    assert_eq!(rt.state.commits, [2]);

    send_key(&mut rt, Key::Left);
    assert_eq!(focused_key(&rt).as_deref(), Some("segment1"));
    send_key(&mut rt, Key::Text(" ".into()));
    repeat_key(&mut rt, Key::Text(" ".into()));
    assert_eq!(rt.state.commits, [2, 1]);

    click_key(&mut rt, "segment0");
    assert_eq!(rt.state.commits, [2, 1, 0]);

    // RTL reverses Left/Right without committing on navigation.
    rt.update(|s, tx| {
        s.locale = "he";
        s.commits.clear();
        tx.focus("segment0", true);
    });
    rt.frame(1.0 / 60.0);
    send_key(&mut rt, Key::Left);
    assert_eq!(focused_key(&rt).as_deref(), Some("segment1"));
    send_key(&mut rt, Key::Right);
    assert_eq!(focused_key(&rt).as_deref(), Some("segment0"));
    assert!(rt.state.commits.is_empty());
}

#[test]
fn permissions_toggle_explicit_commit_rtl_and_aria_disabled_focus_retention() {
    struct App {
        selected: usize,
        busy: bool,
        locale: &'static str,
        commits: Vec<usize>,
        default_hits: usize,
    }

    let mut rt = Runtime::new(
        App {
            selected: 1,
            busy: false,
            locale: "en",
            commits: Vec::new(),
            default_hits: 0,
        },
        |s, cx| {
            layout::render_with_dark(cx, true, |_| {
                col()
                    .w_full()
                    .h_full()
                    .child(
                        crate::status_panel::permissions_toggle(
                            "Permissions",
                            ["Autonomous", "Supervised"],
                            Some(s.selected),
                            s.busy,
                            s.locale,
                            |s: &mut App, i| {
                                s.selected = i;
                                s.commits.push(i);
                            },
                        )
                        .key("permission-mode"),
                    )
                    .child(
                        el().key("default-btn")
                            .role("button")
                            .label("Submit")
                            .size(60.0, 28.0)
                            .focusable(true)
                            .default_button()
                            .on_press(|s: &mut App| s.default_hits += 1),
                    )
            })
        },
        (320.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    rt.update(|_, tx| tx.focus("segment1", true));
    rt.frame(1.0 / 60.0);
    send_key(&mut rt, Key::Left);
    assert_eq!(focused_key(&rt).as_deref(), Some("segment0"));
    send_key(&mut rt, Key::End);
    assert_eq!(focused_key(&rt).as_deref(), Some("segment1"));
    send_key(&mut rt, Key::Home);
    assert_eq!(focused_key(&rt).as_deref(), Some("segment0"));
    assert!(rt.state.commits.is_empty());

    send_key(&mut rt, Key::Enter);
    repeat_key(&mut rt, Key::Enter);
    assert_eq!(rt.state.commits, [0]);
    assert_eq!(rt.state.default_hits, 0);

    // RTL keeps Left/Right navigation focus-only.
    rt.update(|s, tx| {
        s.locale = "he";
        tx.focus("segment0", true);
    });
    rt.frame(1.0 / 60.0);
    send_key(&mut rt, Key::Left);
    assert_eq!(focused_key(&rt).as_deref(), Some("segment1"));
    send_key(&mut rt, Key::Right);
    assert_eq!(focused_key(&rt).as_deref(), Some("segment0"));
    assert_eq!(rt.state.commits, [0]);

    // Busy state keeps focusable aria-disabled segments while suppressing commits and Enter leak.
    rt.update(|s, _| s.busy = true);
    rt.frame(1.0 / 60.0);
    let tree = rt.accessibility_json();
    let seg0 = find_a11y(&tree, "segment0").expect("segment0");
    assert!(has_state(seg0, "focused"));
    assert!(has_state(seg0, "disabled"));

    send_key(&mut rt, Key::Left);
    assert_eq!(focused_key(&rt).as_deref(), Some("segment1"));
    send_key(&mut rt, Key::Enter);
    send_key(&mut rt, Key::Text(" ".into()));
    click_key(&mut rt, "segment0");
    assert_eq!(rt.state.commits, [0]);
    assert_eq!(rt.state.default_hits, 0);
}

#[test]
fn custom_segmented_follows_focus_skips_disabled_and_respects_rtl() {
    struct App {
        selected: usize,
        rtl: bool,
        hits: Vec<usize>,
    }

    let mut rt = Runtime::new(
        App {
            selected: 0,
            rtl: false,
            hits: Vec::new(),
        },
        |s, cx| {
            layout::render_with_dark(cx, true, |_| {
                let group = CustomSegmented::new("custom-group", "Choice")
                    .selected(Some(s.selected))
                    .items([
                        CustomSegment::new("seg-0", "Zero", el().size(48.0, 24.0)),
                        CustomSegment::new("seg-1", "One", el().size(48.0, 24.0)).disabled(true),
                        CustomSegment::new("seg-2", "Two", el().size(48.0, 24.0)),
                        CustomSegment::new("seg-3", "Three", el().size(48.0, 24.0)),
                    ])
                    .on_select(|s: &mut App, i| {
                        s.selected = i;
                        s.hits.push(i);
                    })
                    .build();
                let wrapper = col().w_full().h_full().child(group);
                if s.rtl {
                    wrapper.dir(Direction::Rtl)
                } else {
                    wrapper
                }
            })
        },
        (320.0, 100.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    rt.update(|_, tx| tx.focus("seg-0", true));
    rt.frame(1.0 / 60.0);

    // Right skips disabled seg-1 and selects seg-2 once.
    send_key(&mut rt, Key::Right);
    assert_eq!(focused_key(&rt).as_deref(), Some("seg-2"));
    assert_eq!(rt.state.hits, [2]);

    // Right advances to seg-3, wraps to seg-0; End/Home land on last/first enabled items.
    send_key(&mut rt, Key::Right);
    assert_eq!(focused_key(&rt).as_deref(), Some("seg-3"));
    send_key(&mut rt, Key::Right);
    assert_eq!(focused_key(&rt).as_deref(), Some("seg-0"));
    assert_eq!(rt.state.hits, [2, 3, 0]);
    send_key(&mut rt, Key::End);
    assert_eq!(rt.state.hits, [2, 3, 0, 3]);
    send_key(&mut rt, Key::Home);
    assert_eq!(rt.state.hits, [2, 3, 0, 3, 0]);

    // Enter/Space activate once while focused without repeat spam.
    send_key(&mut rt, Key::Enter);
    repeat_key(&mut rt, Key::Enter);
    send_key(&mut rt, Key::Text(" ".into()));
    repeat_key(&mut rt, Key::Text(" ".into()));
    assert_eq!(rt.state.hits, [2, 3, 0, 3, 0, 0, 0]);

    // Disabled middle item ignores clicks.
    click_key(&mut rt, "seg-1");
    assert_eq!(rt.state.hits, [2, 3, 0, 3, 0, 0, 0]);

    // Inherited RTL inverts Left/Right across 3 enabled items while still skipping disabled seg-1.
    rt.update(|s, tx| {
        s.rtl = true;
        s.hits.clear();
        tx.focus("seg-0", true);
    });
    rt.frame(1.0 / 60.0);
    send_key(&mut rt, Key::Left);
    assert_eq!(focused_key(&rt).as_deref(), Some("seg-2"));
    assert_eq!(rt.state.hits, [2]);
    send_key(&mut rt, Key::Left);
    assert_eq!(focused_key(&rt).as_deref(), Some("seg-3"));
    assert_eq!(rt.state.hits, [2, 3]);
    send_key(&mut rt, Key::Right);
    assert_eq!(focused_key(&rt).as_deref(), Some("seg-2"));
    assert_eq!(rt.state.hits, [2, 3, 2]);
}

#[test]
fn disabled_segments_and_theme_segments_suppress_activation() {
    #[derive(Default)]
    struct App {
        hits: usize,
    }

    let mut rt = Runtime::new(
        App::default(),
        |_, cx| {
            layout::render_with_dark(cx, true, |_| {
                col()
                    .w_full()
                    .h_full()
                    .child(
                        crate::settings::segments(
                            "Protocol",
                            &["HTTPS", "HTTP"],
                            Some(0),
                            true,
                            |s: &mut App, _| s.hits += 1,
                        )
                        .key("disabled-kit-seg"),
                    )
                    .child(crate::settings::theme_segments(
                        "disabled-theme",
                        "Appearance",
                        &["Auto", "Dark", "Light"],
                        Some(0),
                        true,
                        |s: &mut App, _| s.hits += 1,
                    ))
            })
        },
        (360.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    assert!(has_state(
        find_a11y(&tree, "disabled-theme-segment1").expect("theme segment1"),
        "disabled"
    ));
    click_key(&mut rt, "disabled-theme-segment1");
    click_key(&mut rt, "segment1");
    assert_eq!(rt.state.hits, 0);
}

#[test]
fn filter_bar_and_panel_script_choice_roving_and_single_validation() {
    use crate::shell::notices::{Filter, filter_bar};

    struct App {
        filter: Filter,
        filter_hits: Vec<Filter>,
        choice: usize,
        choice_hits: Vec<usize>,
    }

    let mut rt = Runtime::new(
        App {
            filter: Filter::All,
            filter_hits: Vec::new(),
            choice: 0,
            choice_hits: Vec::new(),
        },
        |s, cx| {
            layout::render_with_dark(cx, true, |_| {
                col()
                    .w_full()
                    .h_full()
                    .child(filter_bar(
                        "Filters",
                        s.filter,
                        [
                            (Filter::All, "All"),
                            (Filter::Info, "Info"),
                            (Filter::Success, "Success"),
                            (Filter::Warning, "Warning"),
                            (Filter::Error, "Error"),
                        ],
                        |s: &mut App, f, _| {
                            s.filter = f;
                            s.filter_hits.push(f);
                        },
                    ))
                    .child(
                        crate::panel_script::choice(
                            "Script mode",
                            &["One", "Two"],
                            Some(s.choice),
                            |s: &mut App, i, _| {
                                s.choice = i;
                                s.choice_hits.push(i);
                            },
                        )
                        .key("script-choice"),
                    )
            })
        },
        (380.0, 140.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    rt.update(|_, tx| tx.focus("notification-filter-all", true));
    rt.frame(1.0 / 60.0);
    send_key(&mut rt, Key::Right);
    assert_eq!(rt.state.filter, Filter::Info);
    send_key(&mut rt, Key::End);
    assert_eq!(rt.state.filter, Filter::Error);
    send_key(&mut rt, Key::Home);
    assert_eq!(rt.state.filter, Filter::All);
    assert_eq!(
        rt.state.filter_hits,
        [Filter::Info, Filter::Error, Filter::All]
    );

    rt.update(|_, tx| tx.focus("segment0", true));
    rt.frame(1.0 / 60.0);
    send_key(&mut rt, Key::Right);
    send_key(&mut rt, Key::Enter);
    repeat_key(&mut rt, Key::Enter);
    assert_eq!(rt.state.choice, 1);
    assert_eq!(rt.state.choice_hits, [1, 1]);
}
