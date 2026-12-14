use super::*;
use crate::{TextRole, layout::Layout, tokens};
use rune::{El, col, text};

#[test]
fn scroll_returns_to_last_offset_after_the_view_unmounts() {
    #[derive(Default)]
    struct Test {
        bookmark: ScrollBookmark,
        hidden: bool,
    }
    fn view(test: &Test, _: &mut rune::Cx<Test>) -> El {
        let mut root = col().full_width().full_height().child(
            crate::layout::button("toggle", false, |test: &mut Test| {
                if !test.hidden {
                    test.bookmark.retain_for_remount();
                }
                test.hidden = !test.hidden;
            })
            .key("toggle"),
        );
        if !test.hidden {
            root = root.child(
                saved_scroll::<Test>("list", &test.bookmark)
                    .children((0..100).map(|n| text(format!("entry {n}")))),
            );
        }
        root
    }
    let mut rt = rune::Runtime::new(
        Test::default(),
        view,
        (340.0, 300.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt.set_wheel_glide(false);
    rt.wheel(160.0, 170.0, -420.0);
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
    let offset = rt.state.bookmark.0.get().0;
    assert!(offset > 100.0, "offset {offset}");
    for _ in 0..2 {
        let (x, y) = rt.find("toggle").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
    }
    assert!(!rt.state.hidden);
    assert_eq!(rt.state.bookmark.0.get(), (offset, false));
}

#[test]
fn fit_modes_exposes_radio_checked_state_and_activates_on_enter_and_space() {
    let mut rt = rune::Runtime::new(
        0usize,
        |selected, cx| {
            crate::layout::render_with_dark(cx, true, |_| {
                fit_modes(
                    &["Files", "Changes", "History"],
                    "View mode",
                    Some(*selected),
                    320.0,
                    |state: &mut usize, idx, _| *state = idx,
                )
            })
        },
        (360.0, 80.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    fn find_accesskit<'a>(tree: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        if tree["key"] == key {
            return Some(tree);
        }
        tree["children"]
            .as_array()?
            .iter()
            .find_map(|child| find_accesskit(child, key))
    }
    let is_checked = |tree: &serde_json::Value, key: &str| {
        let node = find_accesskit(tree, key).unwrap_or_else(|| panic!("missing radio {key}"));
        assert_eq!(node["role"], "radio-button");
        node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == "checked"))
    };
    let tree = rt.accessibility_json();
    assert!(is_checked(&tree, "git-mode-segment0"));
    assert!(!is_checked(&tree, "git-mode-segment1"));

    // Focus git-mode-segment1 and activate with Space.
    rt.update(|_, tx| tx.focus("git-mode-segment1", true));
    rt.frame(0.016);
    rt.key(rune::KeyEvent {
        key: rune::Key::Text(" ".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.016);
    assert_eq!(rt.state, 1, "Space must activate focused fit_modes radio");
    let tree_after = rt.accessibility_json();
    assert!(is_checked(&tree_after, "git-mode-segment1"));
    assert!(!is_checked(&tree_after, "git-mode-segment0"));

    // Focus git-mode-segment2 and activate with Enter.
    rt.update(|_, tx| tx.focus("git-mode-segment2", true));
    rt.frame(0.016);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    rt.frame(0.016);
    assert_eq!(rt.state, 2, "Enter must activate focused fit_modes radio");
}

#[test]
fn diff_body_hides_file_header_heading_and_sticky_overlay() {
    fn count_headings(node: &serde_json::Value) -> usize {
        let own = usize::from(node.get("role").and_then(|v| v.as_str()) == Some("heading"));
        let kids = node
            .get("children")
            .and_then(|v| v.as_array())
            .map_or(0, |a| a.iter().map(count_headings).sum());
        own + kids
    }

    let old: String = (1..=30).map(|i| format!("let line_{i} = {i};\n")).collect();
    let mut new = old.clone();
    new.push_str("let added = 31;\n");
    let state = crate::git_diff::DiffState::new(vec![crate::git_diff::FileDiff::from_texts(
        "src/lib.rs",
        &old,
        &new,
    )]);

    let mut rt = rune::Runtime::new(
        state,
        |s, cx| {
            crate::layout::render_with_dark(cx, true, |_| {
                col().full_width().full_height().child(diff_body(
                    s,
                    "git-panel-headerless".into(),
                    |s: &crate::git_diff::DiffState| s,
                    |s: &mut crate::git_diff::DiffState| s,
                    None,
                ))
            })
        },
        (480.0, 200.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    for _ in 0..10 {
        rt.frame(0.016);
    }

    let elements = rt.elements();
    let header_row = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("df0"))
        .expect("df0 row");
    assert!(
        header_row.rect[3].abs() < 0.01,
        "headerless diff_body must give df0 zero height: {:?}",
        header_row.rect
    );
    let first_line = elements
        .iter()
        .find(|el| el.key.as_deref().is_some_and(|k| k.starts_with("df0.")))
        .expect("first diff row");
    assert!(
        first_line.rect[1].abs() < 0.5,
        "first diff row must start at y=0 without negative offset: {:?}",
        first_line.rect
    );
    assert_eq!(
        count_headings(&rt.accessibility_json()),
        0,
        "headerless diff_body must emit no hidden heading node"
    );

    rt.set_wheel_glide(false);
    for _ in 0..8 {
        rt.wheel(240.0, 100.0, -40.0);
        rt.frame(0.016);
    }
    for _ in 0..10 {
        rt.frame(0.016);
    }
    assert!(
        rt.elements()
            .iter()
            .all(|el| el.key.as_deref() != Some("sticky")),
        "headerless diff_body must not mount a sticky overlay on scroll"
    );
}

#[test]
fn compact_file_actions_uses_shaped_width_across_scripts_counts_and_zoom() {
    assert!(!compact_file_actions(260.0, "src/lib.rs", Some((1, 0))));
    assert!(!compact_file_actions(
        360.0,
        "src/styles/panels/git-history.css",
        Some((34, 0))
    ));
    assert!(compact_file_actions(
        260.0,
        "src/components/git-panel.tsx",
        Some((4, 2))
    ));

    let narrow_budget = file_row_budget("iiiiiiiiiiii.rs", Some((1, 0)));
    let wide_budget = file_row_budget("WWWWWWWWWWWW.rs", Some((1, 0)));
    assert!(
        wide_budget > narrow_budget + 20.0,
        "shaped advance must distinguish proportional widths: narrow={narrow_budget}, wide={wide_budget}"
    );
    let mid = (narrow_budget + wide_budget) * 0.5;
    assert!(!compact_file_actions(mid, "iiiiiiiiiiii.rs", Some((1, 0))));
    assert!(compact_file_actions(mid, "WWWWWWWWWWWW.rs", Some((1, 0))));

    let small_counts = file_row_budget("src/lib.rs", Some((1, 0)));
    let large_counts = file_row_budget("src/lib.rs", Some((12345, 6789)));
    assert!(
        large_counts > small_counts + 20.0,
        "large diff counts must widen required row budget: small={small_counts}, large={large_counts}"
    );

    let german = "src/Einstellungen/Wiederherstellungsoptionen.rs";
    let russian = "src/Настройки/Конфигурация.rs";
    let japanese = "src/設定/ファイル管理.rs";
    let hebrew = "src/הגדרות/מערכת.rs";
    for path in [german, russian, japanese, hebrew] {
        let budget = file_row_budget(path, Some((4, 2)));
        assert!(
            compact_file_actions(budget - 2.0, path, Some((4, 2))),
            "expected compact overflow below budget ({budget}) for {path}"
        );
        assert!(
            !compact_file_actions(budget + 1.0, path, Some((4, 2))),
            "expected inline actions above budget ({budget}) for {path}"
        );
    }

    // Verify rendered geometry matches file_row_budget under UI zoom and 2x HiDPI scale.
    let budget = file_row_budget(german, Some((4, 2)));
    let zoom = 1.5;
    let mut rt = rune::Runtime::new(
        (german.to_owned(), budget, zoom),
        |(path, width, zoom), cx| {
            cx.zoom(*zoom);
            crate::layout::render_with_dark(cx, true, |_| {
                let actions = file_row_actions(true)
                    .child(crate::action_menu::MenuTrigger::compact("Preview").build(false, None))
                    .child(crate::action_menu::MenuTrigger::compact("Stage").build(false, None))
                    .child(crate::action_menu::MenuTrigger::compact("More").build(false, None));
                let item = file_item(
                    path.clone(),
                    "M".into(),
                    false,
                    Some((4, 2)),
                    path.clone(),
                    false,
                    false,
                    false,
                    |_: &mut (String, f32, f32), _, _| {},
                );
                col()
                    .w(*width)
                    .child(file_row(false).child(item).child(actions))
            })
        },
        ((budget * zoom).ceil(), 120.0),
        rune::Env::new(true, 2.0),
    );
    rt.frame(0.0);
    let path_el = rt
        .elements()
        .into_iter()
        .find(|el| el.text.as_deref() == Some(german))
        .expect("rendered German path");
    let expected = rune::text::measure_with(
        german,
        &[],
        tokens(true).text(TextRole::Small),
        None,
        rune::text::RichLayoutOptions::new().direction(rune::Direction::Ltr),
    )
    .0;
    assert!(
        path_el.rect[2] + 0.5 >= expected,
        "at file_row_budget ({budget}) under zoom={zoom}, path rect ({}) must fit shaped width ({expected})",
        path_el.rect[2]
    );
}

#[test]
fn discard_scrolls_to_the_full_deletion_warning_after_eight_paths() {
    let mut paths: Vec<_> = (1..=8).map(|i| format!("modified-{i}.rs")).collect();
    let warning = format!("{}untracked.rs · Delete", "x".repeat(90));
    paths.push(warning.clone());
    let mut rt = rune::Runtime::new(
        paths,
        |paths, cx| {
            crate::layout::render(cx, |_| {
                let modal = discard_confirmation(
                    "Discard changes",
                    "This cannot be undone.",
                    "Changes · 9 changed files",
                    paths,
                    "Cancel",
                    "Discard",
                    false,
                    false,
                    |_: &mut Vec<String>, _| {},
                    |_, _| panic!("unexpected discard"),
                );
                crate::layout::with_overlays(col().w_full().h_full(), vec![modal])
            })
        },
        (360.0, 320.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    assert_eq!(rt.presented_focus_key(), Some(DISCARD_CANCEL));
    rt.update(|_, tx| tx.focus("git-discard-paths", true));
    rt.frame(0.0);
    rt.key(rune::KeyEvent {
        key: rune::Key::End,
        mods: Default::default(),
    });
    rt.frame(0.016);
    assert!(rt.accessibility_json().to_string().contains(&warning));
    let last = rt
        .elements()
        .into_iter()
        .find(|e| e.text.as_ref() == Some(&warning))
        .unwrap();
    assert!(last.rect[3] > tokens(false).text(TextRole::Small).line_px());
    assert!(last.visible[3] >= last.rect[3] - 1.0);
    assert!(rt.find(DISCARD_CONFIRM).unwrap().1 < 320.0);
}

#[test]
fn split_wrap_explanation_is_reachable_by_tab_without_enabling_wrap() {
    for split in [false, true] {
        let mut rt = rune::Runtime::new(
            (split, 0usize),
            |&(split, _), cx| {
                crate::layout::render(cx, |_| {
                    chrome()
                        .child(
                            header_icon_button(
                                &FOLD_VERTICAL,
                                "Context",
                                false,
                                Some(false),
                                |_: &mut (bool, usize), _| {},
                            )
                            .key("context"),
                        )
                        .child(
                            header_icon_button_with_help(
                                &WRAP_TEXT,
                                "Wrap",
                                split.then(|| "Unified view only".into()),
                                split,
                                Some(true),
                                |s: &mut (bool, usize), _| s.1 += 1,
                            )
                            .key("wrap"),
                        )
                })
            },
            (420.0, 120.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus("context", true));
        rt.frame(0.0);
        let mut press = |key| {
            let event = rune::KeyEvent {
                key,
                mods: rune::Mods::default(),
            };
            rt.key(event.clone());
            rt.key_up(event);
            rt.frame(0.0);
            rt.elements().into_iter().find(|e| e.focused).unwrap()
        };
        let focused = press(rune::Key::Tab);
        assert_eq!(focused.key.as_deref(), Some("wrap"), "split={split}");
        if split {
            assert_eq!(focused.help.as_deref(), Some("Unified view only"));
        }
        press(rune::Key::Enter);
        assert_eq!(rt.state.1, usize::from(!split));
    }
}
