use super::*;
use crate::{
    TextRole,
    icons::{COPY, PENCIL, TRASH},
    layout,
};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, col, el};

#[derive(Default)]
struct RowState {
    dark: bool,
    disabled: bool,
    selected: bool,
    activations: usize,
    action_clicks: usize,
    danger_clicks: usize,
    favorite: bool,
}

fn selectable_rows_view(s: &RowState, cx: &mut Cx<RowState>) -> El {
    cx.web_focus();
    layout::with_appearance(s.dark, || {
        let t = tokens(s.dark);
        let style = t.text(TextRole::UiSmall);
        let ink = t.color("text-primary");
        col()
            .w(280.0)
            .child(
                ListRow::tree_item("Tree row", s.selected)
                    .key("tree-row")
                    .selection(RowSelection::Highlight)
                    .divider(RowDivider::Base)
                    .min_height(DESKTOP_ROW_MIN_HEIGHT)
                    .padding(8.0, 4.0)
                    .disabled(s.disabled)
                    .child(row_title("Tree row", style, ink))
                    .on_press_tx(|s: &mut RowState, _| s.activations += 1)
                    .build_for(s.dark),
            )
            .child(
                ListRow::option("Option row", s.selected)
                    .key("option-row")
                    .selection(RowSelection::Menu)
                    .min_height(DESKTOP_ROW_MIN_HEIGHT)
                    .padding(8.0, 4.0)
                    .disabled(s.disabled)
                    .child(row_title("Option row", style, ink))
                    .on_press_tx(|s: &mut RowState, _| s.activations += 1)
                    .build_for(s.dark),
            )
            .child(
                ListRow::button("Button row")
                    .key("button-row")
                    .divider(RowDivider::Base)
                    .min_height(DESKTOP_ROW_MIN_HEIGHT)
                    .padding(8.0, 4.0)
                    .disabled(s.disabled)
                    .child(row_literal("/repo/src/main.rs", style, ink))
                    .on_press_tx(|s: &mut RowState, _| s.activations += 1)
                    .build_for(s.dark),
            )
    })
}

fn find_a11y<'a>(
    node: &'a rune::rune_json::Value,
    key: &str,
) -> Option<&'a rune::rune_json::Value> {
    if node["key"] == key {
        return Some(node);
    }
    node["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_a11y(child, key))
}

#[test]
fn selectable_rows_expose_roles_and_activate_once_when_enabled() {
    for dark in [false, true] {
        for disabled in [false, true] {
            let mut rt = Runtime::new(
                RowState {
                    dark,
                    disabled,
                    selected: true,
                    ..RowState::default()
                },
                selectable_rows_view,
                (320.0, 200.0),
                Env::new(dark, 1.0),
            );
            rt.frame(0.0);

            let elements = rt.elements();
            for (key, expected_role) in [
                ("tree-row", "treeitem"),
                ("option-row", "option"),
                ("button-row", "button"),
            ] {
                let info = elements
                    .iter()
                    .find(|item| item.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("missing {key}"));
                assert_eq!(info.role, expected_role);
                assert_eq!(info.focusable, !disabled);
            }

            let tree = rt.accessibility_json();
            let tree_node = find_a11y(&tree, "tree-row").expect("tree-row in a11y");
            assert!(
                tree_node["states"]
                    .as_array()
                    .is_some_and(|states| states.iter().any(|v| v == "selected")),
                "selected tree row must expose selected state: {tree_node}"
            );

            let (x, y) = rt.find("tree-row").expect("tree-row center");
            rt.pointer_down(x, y);
            rt.frame(0.02);
            rt.pointer_up(x, y);
            rt.frame(0.02);
            assert_eq!(rt.state.activations, usize::from(!disabled));

            rt.update(|_, tx| tx.focus("button-row", true));
            rt.frame(0.02);
            let enter = KeyEvent {
                key: Key::Enter,
                mods: Mods::default(),
            };
            rt.key(enter.clone());
            rt.frame(0.02);
            rt.key_up(enter);
            rt.frame(0.02);
            assert_eq!(rt.state.activations, if disabled { 0 } else { 2 });
        }
    }
}

fn row_actions_view(s: &RowState, cx: &mut Cx<RowState>) -> El {
    cx.web_focus();
    layout::with_appearance(true, || {
        let hover_row =
            selectable_row_shell(true, false, RowSelection::Neutral, RowDivider::Base, true)
                .key("hover-row")
                .min_h(DESKTOP_ROW_MIN_HEIGHT)
                .px(8.0)
                .child(el().grow(1.0).h(DESKTOP_ROW_MIN_HEIGHT))
                .child(
                    RowActions::new(RowActionReveal::HoverOrFocus)
                        .key("actions-hover")
                        .child(row_action(
                            "act-copy",
                            &COPY,
                            "Copy",
                            false,
                            RowActionTone::Default,
                            |s: &mut RowState, _| s.action_clicks += 1,
                        ))
                        .child(row_action(
                            "act-disabled",
                            &PENCIL,
                            "Rename",
                            true,
                            RowActionTone::Default,
                            |s: &mut RowState, _| s.action_clicks += 1,
                        ))
                        .child(row_action(
                            "act-delete",
                            &TRASH,
                            "Delete",
                            false,
                            RowActionTone::Danger,
                            |s: &mut RowState, _| s.danger_clicks += 1,
                        ))
                        .child(row_favorite(
                            "act-favorite",
                            "Favorite",
                            false,
                            s.favorite,
                            |s: &mut RowState, _| s.favorite = !s.favorite,
                        ))
                        .build_for(true),
                );

        let always_row =
            selectable_row_shell(true, false, RowSelection::Neutral, RowDivider::None, true)
                .key("always-row")
                .min_h(DESKTOP_ROW_MIN_HEIGHT)
                .px(8.0)
                .child(el().grow(1.0).h(DESKTOP_ROW_MIN_HEIGHT))
                .child(
                    RowActions::new(RowActionReveal::Always)
                        .key("actions-always")
                        .child(row_action(
                            "always-copy",
                            &COPY,
                            "Copy",
                            false,
                            RowActionTone::Default,
                            |s: &mut RowState, _| s.action_clicks += 1,
                        ))
                        .build_for(true),
                );

        col().w(280.0).child(hover_row).child(always_row)
    })
}

fn find_el(rt: &Runtime<RowState>, key: &str) -> rune::ElementInfo {
    rt.elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing element {key}"))
}

#[test]
fn row_actions_preserve_focus_disabled_and_click_interactions() {
    let mut rt = Runtime::new(
        RowState::default(),
        row_actions_view,
        (320.0, 140.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Always-visible row action activates on click.
    let (ax, ay) = rt.find("always-copy").expect("always-copy");
    rt.pointer_down(ax, ay);
    rt.frame(0.05);
    rt.pointer_up(ax, ay);
    rt.frame(0.05);
    assert_eq!(rt.state.action_clicks, 1);

    // Hover and leave the row, then focus the disabled inline action: it stays focusable for
    // explanations and remains inert on activation.
    let (rx, ry) = rt.find("hover-row").expect("hover-row");
    rt.pointer_move(rx, ry);
    rt.frame(0.1);
    rt.pointer_leave();
    rt.frame(0.1);

    rt.update(|_, tx| tx.focus("act-disabled", true));
    rt.frame(0.1);
    let disabled_btn = find_el(&rt, "act-disabled");
    assert!(disabled_btn.focusable);
    assert!(disabled_btn.focused);
    let enter = KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    };
    rt.key(enter.clone());
    rt.frame(0.02);
    rt.key_up(enter);
    rt.frame(0.02);
    assert_eq!(rt.state.action_clicks, 1);

    // Danger action activates on click.
    let (dx, dy) = rt.find("act-delete").expect("act-delete");
    rt.pointer_move(dx, dy);
    rt.frame(0.3);
    rt.pointer_down(dx, dy);
    rt.frame(0.05);
    rt.pointer_up(dx, dy);
    rt.frame(0.05);
    assert_eq!(rt.state.danger_clicks, 1);

    // Favorite toggle at the trailing edge toggles state on click.
    let (fx, fy) = rt.find("act-favorite").expect("act-favorite");
    rt.pointer_down(fx, fy);
    rt.frame(0.05);
    rt.pointer_up(fx, fy);
    rt.frame(0.05);
    assert!(rt.state.favorite);
}

#[test]
fn tree_item_rows_expose_level_expanded_and_position_without_conflating_option_or_button() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            cx.web_focus();
            layout::with_appearance(true, || {
                let t = tokens(true);
                let style = t.text(TextRole::UiSmall);
                let ink = t.color("text-primary");
                col()
                    .w(280.0)
                    .child(
                        col()
                            .role("tree")
                            .label("Tree")
                            .child(
                                ListRow::<()>::tree_item("Branch", true)
                                    .key("branch")
                                    .tree_level(1)
                                    .tree_expanded(Some(true))
                                    .tree_position(1, 2)
                                    .min_height(DESKTOP_ROW_MIN_HEIGHT)
                                    .child(row_title("Branch", style, ink))
                                    .build_for(true),
                            )
                            .child(
                                ListRow::<()>::tree_item("Leaf", false)
                                    .key("leaf")
                                    .tree_level(2)
                                    .tree_expanded(None)
                                    .tree_position(2, 3)
                                    .min_height(DESKTOP_ROW_MIN_HEIGHT)
                                    .child(row_title("Leaf", style, ink))
                                    .build_for(true),
                            ),
                    )
                    .child(
                        col().role("listbox").label("Options").child(
                            ListRow::<()>::option("Opt", true)
                                .key("opt")
                                .min_height(DESKTOP_ROW_MIN_HEIGHT)
                                .child(row_title("Opt", style, ink))
                                .build_for(true),
                        ),
                    )
                    .child(
                        ListRow::<()>::button("Act")
                            .key("act")
                            .min_height(DESKTOP_ROW_MIN_HEIGHT)
                            .child(row_title("Act", style, ink))
                            .build_for(true),
                    )
            })
        },
        (320.0, 240.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();

    let branch = find_a11y(&tree, "branch").expect("branch node");
    assert_eq!(branch["role"], "tree-item");
    assert_eq!(branch["level"], 1);
    assert_eq!(branch["position"], 1);
    assert_eq!(branch["setSize"], 2);
    let branch_states = branch["states"].as_array().unwrap();
    assert!(branch_states.iter().any(|s| s == "selected"));
    assert!(branch_states.iter().any(|s| s == "expanded"));

    let leaf = find_a11y(&tree, "leaf").expect("leaf node");
    assert_eq!(leaf["role"], "tree-item");
    assert_eq!(leaf["level"], 2);
    assert_eq!(leaf["position"], 2);
    assert_eq!(leaf["setSize"], 3);
    let leaf_states = leaf["states"].as_array();
    assert!(!leaf_states.is_some_and(|s| s.iter().any(|v| v == "expanded" || v == "collapsed")));

    let opt = find_a11y(&tree, "opt").expect("option node");
    assert_eq!(opt["role"], "list-box-option");
    assert!(opt["level"].is_null());

    let act = find_a11y(&tree, "act").expect("button node");
    assert_eq!(act["role"], "button");
    assert!(act["level"].is_null());
}
