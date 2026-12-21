use super::*;
use rune::{Cx, Env, Key, KeyEvent, Mods, Runtime};

#[derive(Default)]
struct App {
    rtl: bool,
    selected: bool,
    expanded: Option<bool>,
    busy: bool,
    clicks: usize,
    actions: usize,
}
fn view(s: &App, cx: &mut Cx<App>) -> El {
    cx.web_focus();
    crate::layout::render(cx, |_| {
        rune::col()
            .w_full()
            .h_full()
            .dir(if s.rtl {
                rune::Direction::Rtl
            } else {
                rune::Direction::Ltr
            })
            .role("tree")
            .child(
                row(
                    s.rtl,
                    Row {
                        label: "src",
                        depth: 1,
                        selected: s.selected,
                        expanded: s.expanded,
                        pos_in_set: Some((2, 4)),
                        icon: &icons::CHEVRON_RIGHT,
                        busy: s.busy,
                        actions: Some(
                            rune::text("Action")
                                .h(24.0)
                                .key("action")
                                .role("button")
                                .label("Preview")
                                .focusable(true)
                                .on_press(|s: &mut App| s.actions += 1),
                        ),
                    },
                )
                .key("row")
                .on_press(|s: &mut App| s.clicks += 1),
            )
    })
}

#[test]
fn busy_folder_exposes_and_clears_accesskit_state() {
    let mut rt = runtime(false, false, Some(true));
    for busy in [true, false] {
        rt.update(move |s, _| s.busy = busy);
        rt.frame(0.02);
        let (_, row) = rt
            .accessibility_tree()
            .nodes
            .into_iter()
            .find(|(_, node)| node.author_id() == Some("row"))
            .unwrap();
        assert_eq!(row.is_busy(), busy);
    }
}
fn runtime(dark: bool, rtl: bool, expanded: Option<bool>) -> Runtime<App> {
    let mut rt = Runtime::new(
        App {
            rtl,
            expanded,
            selected: true,
            ..App::default()
        },
        view,
        (360.0, 80.0),
        Env::new(dark, 1.0),
    );
    rt.frame(0.0);
    rt
}
#[test]
fn row_retains_names_levels_selection_and_lazy_branch_semantics() {
    for dark in [false, true] {
        for rtl in [false, true] {
            for expanded in [None, Some(false), Some(true)] {
                let rt = runtime(dark, rtl, expanded);
                let tree = rt.accessibility_json();
                fn find<'a>(
                    tree: &'a rune::rune_json::Value,
                    role: &str,
                ) -> Option<&'a rune::rune_json::Value> {
                    if tree["role"] == role {
                        return Some(tree);
                    }
                    tree["children"]
                        .as_array()?
                        .iter()
                        .find_map(|child| find(child, role))
                }
                let row = find(&tree, "tree-item").unwrap_or_else(|| panic!("{tree}"));
                assert_eq!(row["name"], "src");
                assert_eq!(row["level"], 1);
                assert_eq!(row["position"], 2);
                assert_eq!(row["setSize"], 4);
                let states = row["states"].as_array().unwrap();
                assert!(states.iter().any(|s| s == "selected"));
                assert_eq!(
                    states.iter().any(|s| s == "expanded"),
                    expanded == Some(true)
                );
                assert_eq!(
                    states.iter().any(|s| s == "collapsed"),
                    expanded == Some(false)
                );
                assert_eq!(find(&tree, "button").unwrap()["name"], "Preview");
            }
        }
    }
}
#[test]
fn caller_owns_row_activation_and_nested_action_does_not_activate_row() {
    let mut rt = runtime(false, false, Some(false));
    let (x, y) = rt.find("row").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    assert_eq!(rt.state.clicks, 1);
    assert_eq!(rt.state.actions, 0);
    let (x, y) = rt.find("action").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    assert_eq!(rt.state.actions, 1);
    assert_eq!(rt.state.clicks, 1);
    rt.update(|_, tx| tx.focus("row", true));
    rt.frame(0.0);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert_eq!(rt.state.clicks, 2);
}

#[test]
fn action_budget_uses_shaped_text_and_overflows_long_german_and_translated_labels() {
    use crate::{
        action_menu::{Item, Menu},
        file_row_actions::{self as row_actions, Actions, Budget},
    };
    use std::rc::Rc;

    let actions_w = 50.0;
    let narrow = action_budget("iiiiiiiiiiii.rs", 0, false, actions_w, false);
    let wide = action_budget("WWWWWWWWWWWW.rs", 0, false, actions_w, false);
    assert!(
        wide > narrow + 20.0,
        "shaped advance must distinguish proportional glyph widths: narrow={narrow}, wide={wide}"
    );

    let german = "Wiederherstellungsoptionen.tsx";
    let russian = "НастройкиПриложения.tsx";
    let japanese = "設定ファイル管理画面.tsx";
    let hebrew = "הגדרות-מערכת-ראשית.tsx";
    let m = |name| tokens(false).metric("workspaceRow", name).px();
    let naive_ja = action_budget("", 0, false, actions_w, false)
        + japanese.chars().count() as f32 * m("fontSize") * 0.55;
    let shaped_ja = action_budget(japanese, 0, false, actions_w, false);
    assert!(
        shaped_ja > naive_ja + 15.0,
        "CJK label must exceed naive 0.55*em estimate: shaped={shaped_ja}, naive={naive_ja}"
    );

    for (label, rtl) in [
        (german, false),
        (russian, false),
        (japanese, false),
        (hebrew, true),
    ] {
        let budget = action_budget(label, 1, false, actions_w, rtl);
        let style = row_label_style(tokens(false));
        let expected_text = rune::text::measure_with(
            label,
            &[],
            style,
            None,
            rune::text::RichLayoutOptions::new().direction(if rtl {
                rune::Direction::Rtl
            } else {
                rune::Direction::Ltr
            }),
        )
        .0;
        let mut rt = Runtime::new(
            (label.to_owned(), rtl, budget, actions_w),
            |(label, rtl, width, actions_w), cx| {
                crate::layout::render_with_dark(cx, false, |_| {
                    rune::col().w(*width).child(row(
                        *rtl,
                        Row {
                            label,
                            depth: 1,
                            selected: false,
                            expanded: None,
                            pos_in_set: None,
                            icon: &icons::FILE_CODE,
                            busy: false,
                            actions: Some(rune::el().size(*actions_w, 24.0)),
                        },
                    ))
                })
            },
            (budget.ceil().max(100.0), 40.0),
            Env::new(false, 2.0),
        );
        rt.frame(0.0);
        let label_el = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("label"))
            .expect("rendered label");
        assert!(
            label_el.rect[2] + 0.5 >= expected_text,
            "at action_budget ({budget}), rendered label room ({}) must fit shaped text ({expected_text}) for {label:?}",
            label_el.rect[2]
        );
    }

    // Overflow decision for a long German label vs a short label at narrow width (and under UI zoom).
    let mut pin = Item::new("preview", "Vorschau", |_: &mut (), _| {});
    pin.checked = Some(false);
    let copy = Item::new("copy", "Pfad kopieren", |_: &mut (), _| {});
    let actions = Rc::new(Actions::new(Menu::new(
        "files",
        "Aktionen",
        vec![Rc::new(pin), Rc::new(copy)],
    )));
    let natural = row_actions::natural_width(&actions);
    let narrow_panel = 220.0;
    let mut rt = Runtime::new(
        (row_actions::State::default(), row_actions::State::default()),
        |_, cx| {
            cx.zoom(1.5);
            rune::el()
        },
        (330.0, 80.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt.update(|(short_state, german_state), tx| {
        row_actions::sync(
            short_state,
            &actions,
            false,
            Budget {
                available: narrow_panel,
                required: action_budget("main.rs", 0, false, natural, false),
            },
            tx,
        );
        row_actions::sync(
            german_state,
            &actions,
            false,
            Budget {
                available: narrow_panel,
                required: action_budget(german, 0, false, natural, false),
            },
            tx,
        );
    });
    assert!(
        !rt.state.0.compact(),
        "short label must stay inline when it fits"
    );
    assert!(
        rt.state.1.compact(),
        "long German label must overflow into compact menu at narrow width"
    );
}

#[test]
fn content_search_submatch_ranges_enforce_utf8_boundaries_disjoint_order_and_cap() {
    let text = "é alpha שלום βeta";
    // 'é' occupies bytes 0..2; mid-char boundary 0..1 must be dropped.
    let mut raw = vec![
        0..1,   // invalid UTF-8 boundary
        0..2,   // valid 'é'
        1..4,   // overlaps previous
        3..8,   // valid "alpha"
        8..8,   // empty
        9..17,  // valid "שלום" (4 Hebrew chars = 8 UTF-8 bytes)
        18..23, // valid "βeta" (β = 2 bytes + "eta" = 3 bytes -> 5 bytes)
        20..99, // out of bounds
    ];
    let kept = search::submatch_ranges(text, &raw);
    assert_eq!(kept, vec![0..2, 3..8, 9..17, 18..23]);

    // More than 32 submatches are capped at MAX_SUBMATCH_HIGHLIGHTS (32).
    let wide = "a ".repeat(40);
    raw = (0..40).map(|i| (i * 2)..(i * 2 + 1)).collect();
    let capped = search::submatch_ranges(&wide, &raw);
    assert_eq!(capped.len(), search::MAX_SUBMATCH_HIGHLIGHTS);
    assert_eq!(capped.first(), Some(&(0..1)));
    assert_eq!(capped.last(), Some(&(62..63)));
}

#[test]
fn content_search_controls_preserve_roles_rtl_and_touch_geometry() {
    #[derive(Default)]
    struct SearchApp {
        edit: rune::TextEdit,
        case_sensitive: bool,
        submits: usize,
        cancels: usize,
        opens: usize,
        rtl: bool,
        touch: bool,
        loading: bool,
    }
    fn search_view(s: &SearchApp, cx: &mut Cx<SearchApp>) -> El {
        cx.web_focus();
        crate::layout::render(cx, |_| {
            let input = crate::layout::hinted_field(&s.edit, "Search in files…")
                .label("Search text in files")
                .on_edit(|app: &mut SearchApp| &mut app.edit);
            let bar = search::bar(
                input,
                search::BarSpec {
                    aria_label: "Search text in files",
                    clear_visible: !s.edit.text.is_empty(),
                    clear_label: "Clear search",
                    case_sensitive: s.case_sensitive,
                    case_label: "Match case",
                    case_disabled: false,
                    submit_label: "Search",
                    submit_disabled: s.edit.text.is_empty(),
                    divider: true,
                    touch: s.touch,
                    rtl: s.rtl,
                },
                |app: &mut SearchApp, _| app.edit = rune::TextEdit::new(""),
                |app: &mut SearchApp, _| app.case_sensitive = !app.case_sensitive,
                |app: &mut SearchApp, _| app.submits += 1,
            );
            let body = if s.loading {
                search::loading_bar(
                    "Searching…",
                    "Cancel",
                    s.touch,
                    s.rtl,
                    |app: &mut SearchApp, _| app.cancels += 1,
                )
            } else {
                search::results_list(
                    vec![search::result_row(
                        "files-content-search-result-0",
                        search::ResultRow {
                            path: "src/lib.rs",
                            line: 12,
                            text: "let café = 1;",
                            submatches: &[4..9],
                            aria_label: "src/lib.rs, line 12: let café = 1;",
                            selected: true,
                            disabled: false,
                            touch: s.touch,
                            rtl: s.rtl,
                        },
                        |app: &mut SearchApp, _| app.opens += 1,
                    )],
                    "File search results",
                    s.rtl,
                )
            };
            rune::col().w_full().h_full().child(bar).child(body)
        })
    }
    for (dark, rtl, touch) in [(false, false, false), (true, true, true)] {
        let mut rt = Runtime::new(
            SearchApp {
                edit: rune::TextEdit::new("café"),
                case_sensitive: true,
                rtl,
                touch,
                ..SearchApp::default()
            },
            search_view,
            (320.0, 240.0),
            Env::new(dark, 1.0),
        );
        rt.frame(0.0);
        let tree = rt.accessibility_json();
        fn by_key<'a>(
            node: &'a rune::rune_json::Value,
            key: &str,
        ) -> Option<&'a rune::rune_json::Value> {
            if node["key"] == key {
                return Some(node);
            }
            node["children"]
                .as_array()?
                .iter()
                .find_map(|child| by_key(child, key))
        }
        assert_eq!(
            by_key(&tree, "files-content-search-bar").unwrap()["role"],
            "search"
        );
        let case_node = by_key(&tree, "files-content-search-case").unwrap();
        assert_eq!(case_node["role"], "button");
        assert!(
            case_node["states"]
                .as_array()
                .unwrap()
                .iter()
                .any(|st| st == "checked")
        );
        let result_node = by_key(&tree, "files-content-search-result-0").unwrap();
        assert_eq!(result_node["role"], "button");
        assert_eq!(result_node["name"], "src/lib.rs, line 12: let café = 1;");

        if touch {
            let result_el = rt
                .elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some("files-content-search-result-0"))
                .unwrap();
            assert!(result_el.rect[3] >= crate::list_row::TOUCH_ROW_MIN_HEIGHT - 0.5);
        }

        rt.update(|app, _| app.loading = true);
        rt.frame(0.0);
        let loading_tree = rt.accessibility_json();
        assert_eq!(
            by_key(&loading_tree, "files-content-search-loading").unwrap()["role"],
            "status"
        );
        assert!(by_key(&loading_tree, "files-content-search-cancel").is_some());
    }
}

#[test]
fn zero_depth_clamps_accessibility_level_to_one() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            crate::layout::render_with_dark(cx, false, |_| {
                rune::col().w_full().role("tree").child(row(
                    false,
                    Row {
                        label: "root-file.rs",
                        depth: 0,
                        selected: false,
                        expanded: None,
                        pos_in_set: None,
                        icon: &icons::FILE_CODE,
                        busy: false,
                        actions: None,
                    },
                ))
            })
        },
        (320.0, 80.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    fn find_treeitem(node: &rune::rune_json::Value) -> Option<&rune::rune_json::Value> {
        if node["role"] == "tree-item" {
            return Some(node);
        }
        node["children"].as_array()?.iter().find_map(find_treeitem)
    }
    let item = find_treeitem(&tree).expect("tree-item node");
    assert_eq!(item["level"], 1);
}

#[test]
fn deep_short_name_keeps_the_actions_that_fit_inline() {
    use crate::{
        action_menu::{Item, Menu},
        file_row_actions as actions,
    };
    use std::rc::Rc;

    let mut preview = Item::new("preview", "Preview", |_: &mut (), _| {});
    preview.checked = Some(false);
    let copy = Item::new("copy", "Copy path", |_: &mut (), _| {});
    let items = actions::Actions::new(Menu::new(
        "files",
        "Actions",
        vec![Rc::new(preview), Rc::new(copy)],
    ));
    let width = actions::natural_width(&items);
    let mut rt = Runtime::new(
        (actions::State::default(), width),
        |&(_, width), cx| {
            crate::layout::render_with_dark(cx, false, |_| {
                rune::col().w_full().child(row(
                    false,
                    Row {
                        label: "a.rs",
                        depth: 14,
                        selected: false,
                        expanded: None,
                        pos_in_set: None,
                        icon: &icons::FILE_CODE,
                        busy: false,
                        actions: Some(rune::el().key("inline").size(width, 24.0)),
                    },
                ))
            })
        },
        (260.0, 80.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let [x, _, w, _] = rt.presented("inline").unwrap().0;
    let label = rt.presented("label").unwrap().0;
    let name_width = rune::text::measure_with(
        "a.rs",
        &[],
        row_label_style(tokens(false)),
        None,
        rune::text::RichLayoutOptions::new(),
    )
    .0;
    assert!(x + w <= 260.0 && label[2] >= name_width);
    let required = action_budget("a.rs", 14, false, width, false);
    rt.update(|(strip, _), tx| {
        actions::sync(
            strip,
            &items,
            false,
            actions::Budget {
                available: 260.0,
                required,
            },
            tx,
        );
    });
    assert!(
        !rt.state.0.compact(),
        "inline fits at 260px but budget requires {required}px"
    );
}
