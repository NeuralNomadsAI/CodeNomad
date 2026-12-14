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
                cx.system_dark(),
                s.rtl,
                Row {
                    label: "src",
                    depth: 1,
                    selected: s.selected,
                    expanded: s.expanded,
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
                    tree: &'a serde_json::Value,
                    role: &str,
                ) -> Option<&'a serde_json::Value> {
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
fn source_geometry_mirrors_indent_and_keeps_14px_icon_and_12px_chevron() {
    for rtl in [false, true] {
        let rt = runtime(false, rtl, Some(false));
        let elements = rt.elements();
        let bounds = |key: &str| {
            elements
                .iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap()
                .rect
        };
        let glyph = bounds("icon");
        let lane = bounds("chevron");
        let whole = bounds("row");
        assert_eq!(whole[3], 30.0, "Source 24px actions plus block padding");
        assert_eq!(glyph[2], 14.0);
        assert_eq!(lane[2], 12.0);
        if rtl {
            assert_eq!(360.0 - lane[0] - lane[2], 22.0);
            assert!(glyph[0] < lane[0]);
        } else {
            assert_eq!(lane[0], 22.0);
            assert!(glyph[0] > lane[0]);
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
                        false,
                        *rtl,
                        Row {
                            label,
                            depth: 1,
                            selected: false,
                            expanded: None,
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
fn zero_depth_clamps_accessibility_level_to_one() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            crate::layout::render_with_dark(cx, false, |_| {
                rune::col().w_full().role("tree").child(row(
                    false,
                    false,
                    Row {
                        label: "root-file.rs",
                        depth: 0,
                        selected: false,
                        expanded: None,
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
    fn find_treeitem(node: &serde_json::Value) -> Option<&serde_json::Value> {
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
        |&(_, width), _| {
            rune::col().w_full().child(row(
                false,
                false,
                Row {
                    label: "a.rs",
                    depth: 14,
                    selected: false,
                    expanded: None,
                    icon: &icons::FILE_CODE,
                    busy: false,
                    actions: Some(rune::el().key("inline").size(width, 24.0)),
                },
            ))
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

#[test]
fn deep_file_keeps_name_and_compact_actions_inside_viewport() {
    use crate::{
        action_menu::{Item, Menu, State},
        file_row_actions as actions,
    };
    use std::rc::Rc;

    struct Scene {
        depth: u32,
        rtl: bool,
        actions: Rc<actions::Actions<Scene>>,
        strip: actions::State,
        menus: State<Scene>,
    }
    const WIDTH: f32 = 260.0;
    const NAME: &str = "long-workspace-filename-that-requires-overflow.rs";
    for depth in [1, 14] {
        for rtl in [false, true] {
            let mut eye = Item::new("preview", "Preview", |_: &mut Scene, _| {});
            eye.checked = Some(false);
            eye.icon = Some(Rc::new(|| action_glyph(&icons::EYE)));
            let copy = Item::new("copy", "Copy path", |_: &mut Scene, _| {});
            let actions = Rc::new(actions::Actions::new(Menu::new(
                "files",
                "Actions",
                vec![Rc::new(eye), Rc::new(copy)],
            )));
            let mut rt = Runtime::new(
                Scene {
                    depth,
                    rtl,
                    actions,
                    strip: Default::default(),
                    menus: Default::default(),
                },
                |s, cx| {
                    crate::layout::render(cx, |_| {
                        let (buttons, _) = actions::view(
                            &s.strip,
                            |s: &mut Scene, _| Some(&mut s.strip),
                            &s.menus,
                            |s| Some(&mut s.menus),
                            s.actions.clone(),
                            actions::Visibility {
                                coarse_pointer: true,
                                focus_within: false,
                            },
                            WIDTH,
                        );
                        let file = row(
                            false,
                            s.rtl,
                            Row {
                                label: NAME,
                                depth: s.depth,
                                selected: false,
                                expanded: None,
                                icon: &icons::FILE_CODE,
                                busy: false,
                                actions: Some(buttons),
                            },
                        );
                        crate::document_reader::viewport(
                            rune::col().w_full().role("tree").child(file),
                            true,
                        )
                    })
                },
                (WIDTH, 80.0),
                Env::new(false, 1.0),
            );
            rt.update(|s, tx| {
                let required = action_budget(
                    NAME,
                    s.depth as usize,
                    false,
                    actions::natural_width(&s.actions),
                    s.rtl,
                );
                actions::sync(
                    &mut s.strip,
                    &s.actions,
                    false,
                    actions::Budget {
                        available: WIDTH,
                        required,
                    },
                    tx,
                );
            });
            rt.frame(0.0);
            assert!(rt.state.strip.compact());
            let elements = rt.elements();
            for key in ["label", "files:pinned:preview", "files:trigger"] {
                let [x, _, w, _] = elements
                    .iter()
                    .find(|e| e.key.as_deref() == Some(key))
                    .unwrap()
                    .rect;
                assert!(
                    x >= -0.5 && w > 0.0 && x + w <= WIDTH + 0.5,
                    "{key} at depth={depth} rtl={rtl}: x={x}, width={w}"
                );
            }
        }
    }
}
