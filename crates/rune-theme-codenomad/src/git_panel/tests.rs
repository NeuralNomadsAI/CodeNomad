use super::*;
use crate::{Space, TextRole, layout::Layout, tokens};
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
fn chrome_branch_section_and_diff_notice_follow_light_and_dark_tokens() {
    fn find_node<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        if node.get("key").and_then(|v| v.as_str()) == Some(key) {
            return Some(node);
        }
        node.get("children")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .find_map(|child| find_node(child, key))
    }

    for dark in [false, true] {
        let mut rt = rune::Runtime::new(
            dark,
            |&dark, cx| {
                crate::layout::render_with_dark(cx, dark, |_| {
                    col()
                        .full_width()
                        .child(chrome().key("chrome"))
                        .child(branch("feat/rust-server".into()).key("branch"))
                        .child(diff_notice("Whitespace only").key("notice"))
                        .child(section(false).key("section-mid"))
                        .child(section(true).key("section-last"))
                })
            },
            (420.0, 280.0),
            rune::Env::new(dark, 1.0),
        );
        rt.frame(0.0);
        let t = tokens(dark);
        let elements = rt.elements();

        let chrome_el = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("chrome"))
            .expect("chrome element");
        assert_eq!(chrome_el.fill, t.color("surface-chrome"));
        assert_eq!(chrome_el.border_color, Some(t.color("border-divider")));

        let branch_el = elements
            .iter()
            .find(|el| el.help.as_deref() == Some("feat/rust-server"))
            .expect("branch title with tooltip for truncated names");
        assert_eq!(t.number("font-size-sm").px(), 12.0);
        assert_eq!(t.number("font-weight-bold").px(), 700.0);
        assert!(
            branch_el.rect[3]
                >= t.number("font-size-sm").px() * t.number("line-height-normal").px() - 0.5,
            "branch title height must match 12px line height"
        );

        let notice_el = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("notice"))
            .expect("diff_notice element");
        let notice_text = elements
            .iter()
            .find(|el| {
                el.text.as_deref() == Some("Whitespace only")
                    && el.path.starts_with(&notice_el.path)
            })
            .expect("diff_notice text element");
        assert_eq!(t.text(TextRole::Label).size, t.number("font-size-sm").px());
        assert_eq!(notice_text.text_color, Some(t.color("text-secondary")));
        assert_eq!(notice_el.border_color, Some(t.color("border-base")));
        let expected_notice_min_h =
            t.text(TextRole::Label).line_px() + 2.0 * t.space(Space::Sm).px();
        assert!(
            notice_el.rect[3] >= expected_notice_min_h,
            "diff_notice height {} must match 12px TextRole::Label + padding ({expected_notice_min_h})",
            notice_el.rect[3]
        );
        let a11y = rt.accessibility_json();
        let notice_node = find_node(&a11y, "notice").expect("notice a11y node");
        assert_eq!(notice_node["role"], "status");
        assert_eq!(notice_node["name"], "Whitespace only");

        let mid_section = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("section-mid"))
            .expect("non-last section");
        assert_eq!(mid_section.border_color, Some(t.color("border-divider")));

        let last_section = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("section-last"))
            .expect("last section");
        assert_eq!(
            last_section.border_color, None,
            "last section must omit bottom border matching Solid last:border-b-0"
        );
    }
}

#[test]
fn stage_action_button_renders_secondary_verb_and_path_with_border() {
    for dark in [false, true] {
        let mut rt = rune::Runtime::new(
            dark,
            |&dark, cx| {
                crate::layout::render_with_dark(cx, dark, |_| {
                    col()
                        .full_width()
                        .child(
                            stage_action_button(
                                "Stage file",
                                Some("src/main.rs"),
                                Some("src/main.rs".into()),
                                false,
                                |_: &mut bool, _| {},
                            )
                            .key("single-stage"),
                        )
                        .child(
                            stage_action_button(
                                "Stage file",
                                Some("src/main.rs"),
                                Some("src/main.rs".into()),
                                true,
                                |_: &mut bool, _| {},
                            )
                            .key("disabled-stage"),
                        )
                        .child(
                            panel_more_button("Load more", None, false, |_: &mut bool, _| {})
                                .key("load-more"),
                        )
                })
            },
            (340.0, 200.0),
            rune::Env::new(dark, 1.0),
        );
        rt.frame(0.0);
        let t = tokens(dark);
        let elements = rt.elements();

        let btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("single-stage"))
            .expect("single-stage button");
        assert_eq!(btn.fill, rune::Color::TRANSPARENT);
        assert_eq!(btn.border_color, None);

        let verb = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-stage-action-verb"))
            .expect("action verb");
        assert_eq!(
            verb.text_color,
            Some(t.color("text-secondary")),
            "stage action verb must use secondary ink in dark={dark}"
        );

        let path = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-stage-action-path"))
            .expect("muted file path");
        assert_eq!(
            path.text_color,
            Some(t.color("text-secondary")),
            "stage action file path must use muted/secondary ink (not blue accent) in dark={dark}"
        );
        assert_ne!(path.text_color, Some(t.color("accent-primary")));

        let disabled_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("disabled-stage"))
            .expect("disabled-stage button");
        assert!((disabled_btn.opacity - 0.5).abs() < 0.01);

        let more = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("load-more"))
            .expect("load-more button");
        assert_eq!(more.border_color, None);
    }
}

#[test]
fn history_subject_and_worktree_picker_follow_solid_typography_and_surface_tokens() {
    for dark in [false, true] {
        for open in [false, true] {
            let mut rt = rune::Runtime::new(
                (dark, open),
                |&(dark, open), cx| {
                    let labels = vec![
                        "CodeNomad · dev".to_string(),
                        "wt-1 · HEAD détachée".to_string(),
                    ];
                    crate::layout::render_with_dark(cx, dark, |_| {
                        let mut overlay = Vec::new();
                        let picker = worktree_picker(
                            &labels,
                            Some("CodeNomad · dev"),
                            "Worktree",
                            Some("D:/CodeNomad"),
                            360.0,
                            open,
                            false,
                            |_: &mut (bool, bool)| {},
                            |_: &mut (bool, bool)| {},
                            |_: &mut (bool, bool), _, _| {},
                            &mut overlay,
                        );
                        let mut root = col()
                            .full_width()
                            .child(history_subject("feat: real bench parity".into()).key("subject"))
                            .child(picker);
                        for layer in overlay {
                            root = root.child(layer);
                        }
                        root
                    })
                },
                (360.0, 320.0),
                rune::Env::new(dark, 1.0),
            );
            rt.frame(0.0);
            let t = tokens(dark);
            let elements = rt.elements();

            let subject = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("subject"))
                .expect("history_subject");
            assert_eq!(t.number("font-size-sm").px(), 12.0);
            assert_eq!(t.number("font-weight-medium").px(), 500.0);
            assert_eq!(subject.text_color, Some(t.color("text-primary")));
            let expected_subject_lh =
                t.number("font-size-sm").px() * t.number("line-height-normal").px();
            assert!(
                (subject.rect[3] - expected_subject_lh).abs() <= 1.0,
                "commit subject height {} must match 12px line height ({expected_subject_lh})",
                subject.rect[3]
            );

            let trigger = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("git-worktree-trigger"))
                .expect("git-worktree-trigger");
            if !open {
                assert_eq!(trigger.fill, t.color("surface-control"));
            }
            assert_eq!(
                trigger.border_color, None,
                "worktree trigger relies on SelectAppearance::Field inset ring without a duplicate outer border"
            );
            let trigger_label = elements
                .iter()
                .find(|el| {
                    el.text.as_deref() == Some("CodeNomad · dev")
                        && el.path.contains("/git-worktree-trigger/")
                })
                .expect("worktree trigger label");
            assert_eq!(
                trigger_label.text_color,
                Some(t.color("text-muted")),
                "worktree trigger ink must stay muted both closed and open (dark={dark}, open={open})"
            );
            assert!(
                trigger_label.rect[3] <= t.text(TextRole::Small).line_px() + 1.0,
                "worktree trigger height {} must stay at 11px TextRole::Small",
                trigger_label.rect[3]
            );

            if open {
                let option_label = elements
                    .iter()
                    .find(|el| {
                        el.text.as_deref() == Some("wt-1 · HEAD détachée")
                            && el.path.contains("/git-worktree-content/")
                    })
                    .expect("open worktree option label");
                assert_eq!(
                    option_label.text_color,
                    Some(t.color("text-primary")),
                    "open worktree options must use text-primary (dark={dark})"
                );
                assert!(
                    option_label.rect[3] >= t.text(TextRole::Body).line_px() - 1.0,
                    "open worktree option height {} must reflect 13px TextRole::Body ({})",
                    option_label.rect[3],
                    t.text(TextRole::Body).line_px()
                );
            }
        }
    }
}

#[test]
fn worktree_menu_is_440px_wide_with_full_path_copy_and_delete() {
    let mut rt = rune::Runtime::new(
        (),
        |_, cx| {
            crate::layout::render_with_dark(cx, true, |_| {
                let mut overlays = Vec::new();
                let ctx = crate::composer::WorktreeBarContext {
                    prefix: "Worktree:".into(),
                    show_prefix: true,
                    compact_icon_only: false,
                    is_root: false,
                    workspace_label: "Workspace".into(),
                };
                let entries = [
                    WorktreeMenuEntry {
                        slug: "root",
                        label: "Workspace",
                        directory: "D:\\CodeNomad",
                        display_path: ".",
                        selected: false,
                        removable: false,
                        selectable: true,
                    },
                    WorktreeMenuEntry {
                        slug: "wt-1",
                        label: "rune/visual-parity-batch2",
                        directory: "D:\\CodeNomad\\.codenomad\\worktrees\\rune-chat-b6-b9-c5",
                        display_path: ".codenomad/worktrees/rune-chat-b6-b9-c5",
                        selected: true,
                        removable: true,
                        selectable: true,
                    },
                ];
                let trigger = crate::composer::with_worktree_bar(ctx, || {
                    session_worktree_bar(
                        WorktreeMenuProps {
                            entries: &entries,
                            current_label: Some("rune/visual-parity-batch2"),
                            unavailable: "Unavailable",
                            create_label: "New worktree",
                            create_description: "From current branch",
                            create_disabled: false,
                            copy_label: "Copy path",
                            open_in_file_manager_label: "Open in file manager",
                            can_open_in_file_manager: false,
                            delete_label: "Delete worktree",
                            viewport_width: 720.0,
                            open: true,
                            disabled: false,
                        },
                        |_: &mut ()| {},
                        |_: &mut ()| {},
                        |_: &mut (), _, _| {},
                        |_: &mut (), _| {},
                        |_: &mut (), _, _| {},
                        |_: &mut (), _, _, _| {},
                        |_: &mut (), _, _| {},
                        &mut overlays,
                    )
                    .unwrap()
                })
                .unwrap();
                let mut root = col().w_full().h_full().child(trigger);
                for layer in overlays {
                    root = root.child(layer);
                }
                root
            })
        },
        (720.0, 480.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    let menu = elements
        .iter()
        .find(|el| el.key.as_deref() == Some(crate::composer::WORKTREE_MENU))
        .expect("worktree menu mounted");
    assert!(
        menu.rect[2] >= 440.0,
        "worktree menu must be >= 440px wide, got {}",
        menu.rect[2]
    );
    assert!(
        elements
            .iter()
            .any(|el| el.text.as_deref() == Some(".codenomad/worktrees/rune-chat-b6-b9-c5")),
        "relative worktree path must be rendered"
    );
    let row = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("session-worktree-row-wt-1"))
        .expect("worktree row");
    assert!(
        row.rect[3] >= 59.0,
        "worktree row must be >= 59px tall, got {}",
        row.rect[3]
    );
    let copy_btn = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("session-worktree-copy-wt-1"))
        .expect("copy path action must be rendered on worktree entry");
    let delete_btn = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("session-worktree-delete-wt-1"))
        .expect("delete action must be rendered on removable worktree entry");
    assert!(
        delete_btn.rect[1] < copy_btn.rect[1]
            && (delete_btn.rect[0] - copy_btn.rect[0]).abs() < 2.0,
        "delete button must be stacked vertically above copy button (delete={:?}, copy={:?})",
        delete_btn.rect,
        copy_btn.rect
    );

    // Narrow 360px viewport clamps the menu width to stay inside the viewport,
    // and disabling the trigger preserves the selected branch label.
    let mut narrow = rune::Runtime::new(
        (),
        |_, cx| {
            crate::layout::render(cx, |_| {
                let mut overlays = Vec::new();
                let ctx = crate::composer::WorktreeBarContext {
                    prefix: "Worktree".into(),
                    show_prefix: true,
                    compact_icon_only: false,
                    is_root: false,
                    workspace_label: "Workspace".into(),
                };
                let entries = [WorktreeMenuEntry {
                    slug: "wt-1",
                    label: "rune/visual-parity-batch2",
                    directory: "D:\\CodeNomad\\.codenomad\\worktrees\\rune-chat-b6-b9-c5",
                    display_path: ".codenomad/worktrees/rune-chat-b6-b9-c5",
                    selected: true,
                    removable: true,
                    selectable: true,
                }];
                let trigger_open = crate::composer::with_worktree_bar(ctx.clone(), || {
                    session_worktree_bar(
                        WorktreeMenuProps {
                            entries: &entries,
                            current_label: Some("rune/visual-parity-batch2"),
                            unavailable: "Unavailable",
                            create_label: "New worktree",
                            create_description: "From current branch",
                            create_disabled: false,
                            copy_label: "Copy path",
                            open_in_file_manager_label: "Open in file manager",
                            can_open_in_file_manager: false,
                            delete_label: "Delete worktree",
                            viewport_width: 360.0,
                            open: true,
                            disabled: false,
                        },
                        |_: &mut ()| {},
                        |_: &mut ()| {},
                        |_: &mut (), _, _| {},
                        |_: &mut (), _| {},
                        |_: &mut (), _, _| {},
                        |_: &mut (), _, _, _| {},
                        |_: &mut (), _, _| {},
                        &mut overlays,
                    )
                    .unwrap()
                })
                .unwrap();
                let mut disabled_overlays = Vec::new();
                let trigger_disabled = crate::composer::with_worktree_bar(ctx, || {
                    session_worktree_bar(
                        WorktreeMenuProps {
                            entries: &entries,
                            current_label: Some("rune/visual-parity-batch2"),
                            unavailable: "Unavailable",
                            create_label: "New worktree",
                            create_description: "From current branch",
                            create_disabled: false,
                            copy_label: "Copy path",
                            open_in_file_manager_label: "Open in file manager",
                            can_open_in_file_manager: false,
                            delete_label: "Delete worktree",
                            viewport_width: 360.0,
                            open: false,
                            disabled: true,
                        },
                        |_: &mut ()| {},
                        |_: &mut ()| {},
                        |_: &mut (), _, _| {},
                        |_: &mut (), _| {},
                        |_: &mut (), _, _| {},
                        |_: &mut (), _, _, _| {},
                        |_: &mut (), _, _| {},
                        &mut disabled_overlays,
                    )
                    .unwrap()
                })
                .unwrap();
                let mut root = col()
                    .w_full()
                    .h_full()
                    .child(trigger_open)
                    .child(trigger_disabled);
                for layer in overlays {
                    root = root.child(layer);
                }
                root
            })
        },
        (360.0, 480.0),
        rune::Env::new(true, 1.0),
    );
    narrow.frame(0.0);
    let narrow_els = narrow.elements();
    let narrow_menu = narrow_els
        .iter()
        .find(|el| el.key.as_deref() == Some(crate::composer::WORKTREE_MENU))
        .expect("narrow worktree menu");
    assert!(
        narrow_menu.rect[2] <= 345.0,
        "worktree menu must clamp to narrow viewport, got {}",
        narrow_menu.rect[2]
    );
    assert!(
        narrow_els
            .iter()
            .all(|el| el.text.as_deref() != Some("Unavailable")),
        "disabled trigger with current_label must not flicker to Unavailable"
    );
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
fn commit_input_avoids_double_border_and_diff_header_keeps_close_on_top_row() {
    let mut rt = rune::Runtime::new(
        rune::edit::TextEdit::new("feat: message"),
        |draft, cx| {
            crate::layout::render_with_dark(cx, true, |_| {
                let long_path = "packages/rune-app/src/git/very/deeply/nested/path/that/must/truncate/cleanly/diff_view.rs";
                let header = chrome()
                    .key("diff-header")
                    .child(diff_heading(
                        diff_title(long_path).help(long_path),
                        diff_subtitle("Workspace · Changes"),
                    ))
                    .child(
                        header_icon_button(
                            &COLUMNS,
                            "Switch to split view",
                            false,
                            Some(false),
                            |_: &mut rune::edit::TextEdit, _| {},
                        )
                        .key("diff-mode"),
                    )
                    .child(
                        crate::window_control::close_button(
                            crate::window_control::CloseKind::Window,
                            "Back to conversation",
                            |_: &mut rune::edit::TextEdit, _| {},
                        )
                        .key("diff-close"),
                    );
                col()
                    .full_width()
                    .child(header)
                    .child(commit_input(
                        draft,
                        "Enter commit message",
                        |s: &mut rune::edit::TextEdit| s,
                        "Commit",
                        false,
                        |_: &mut rune::edit::TextEdit, _| {},
                    ))
                    .child(clipped_path(long_path).key("recovery-path"))
            })
        },
        (360.0, 240.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    let mode_btn = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("diff-mode"))
        .expect("diff-mode");
    let close_btn = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("diff-close"))
        .expect("diff-close");
    assert!(
        (close_btn.rect[1] - mode_btn.rect[1]).abs() < 2.0,
        "close button must never wrap onto a second row (mode={:?}, close={:?})",
        mode_btn.rect,
        close_btn.rect
    );
    let commit_btn = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("git-commit"))
        .expect("git-commit");
    assert_eq!(commit_btn.role, "button");
    let recovery = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("recovery-path"))
        .expect("recovery-path");
    assert!(recovery.help.is_some());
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
