use super::*;
use crate::{
    TextRole,
    icon_button::{IconButton, IconButtonProfile},
    icons::{COPY, PENCIL, PLUS, TRASH},
    kit,
};
use rune::{Color, Cx, El, Env, Key, KeyEvent, Mods, Runtime, col, el};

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
                    .divider(RowDivider::Subtle)
                    .min_height(DESKTOP_ROW_MIN_HEIGHT)
                    .padding(8.0, 4.0)
                    .disabled(s.disabled)
                    .child(row_literal("/repo/src/main.rs", style, ink))
                    .on_press_tx(|s: &mut RowState, _| s.activations += 1)
                    .build_for(s.dark),
            )
    })
}

fn find_a11y<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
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
                        .child(row_action_with_description(
                            "act-disabled",
                            &PENCIL,
                            "Rename",
                            Some("Unavailable while busy"),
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

fn icon_color(rt: &Runtime<RowState>, button_key: &str) -> Color {
    let elements = rt.elements();
    let parent = elements
        .iter()
        .find(|el| el.key.as_deref() == Some(button_key))
        .unwrap_or_else(|| panic!("missing button {button_key}"));
    let prefix = format!("{}/", parent.path);
    elements
        .iter()
        .find(|el| el.key.as_deref() == Some("icon") && el.path.starts_with(&prefix))
        .and_then(|el| el.text_color)
        .unwrap_or_else(|| panic!("missing icon under {button_key}"))
}

fn assert_color_eq(actual: Color, expected: Color, context: &str) {
    assert!(
        (actual.r - expected.r).abs() < 1e-4
            && (actual.g - expected.g).abs() < 1e-4
            && (actual.b - expected.b).abs() < 1e-4
            && (actual.a - expected.a).abs() < 1e-4,
        "{context}: expected {expected:?}, got {actual:?}"
    );
}

#[test]
fn row_actions_reveal_on_hover_and_focus_and_preserve_danger_and_disabled_reachability() {
    let mut rt = Runtime::new(
        RowState::default(),
        row_actions_view,
        (320.0, 140.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // HoverOrFocus starts hidden; Always starts visible.
    assert_eq!(find_el(&rt, "actions-hover").opacity, 0.0);
    assert_eq!(find_el(&rt, "actions-always").opacity, 1.0);

    // Hovering the row reveals its action strip.
    let [rx, ry, _, rh] = find_el(&rt, "hover-row").visible;
    rt.pointer_move(rx + 12.0, ry + rh * 0.5);
    rt.frame(0.1);
    assert_eq!(find_el(&rt, "actions-hover").opacity, 1.0);

    // Leaving hides it again; keyboard focus inside the row reveals it.
    rt.pointer_leave();
    rt.frame(0.1);
    assert_eq!(find_el(&rt, "actions-hover").opacity, 0.0);

    rt.update(|_, tx| tx.focus("act-disabled", true));
    rt.frame(0.1);
    assert_eq!(find_el(&rt, "actions-hover").opacity, 1.0);

    // Disabled inline action stays focusable for explanations but inert on activation.
    let disabled_btn = find_el(&rt, "act-disabled");
    assert!(disabled_btn.focusable);
    let enter = KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    };
    rt.key(enter.clone());
    rt.frame(0.02);
    rt.key_up(enter);
    rt.frame(0.02);
    assert_eq!(rt.state.action_clicks, 0);

    // Danger action rests muted and switches to danger ink on hover.
    let k = kit(true);
    let [_, _, danger_ink] = crate::tokens::danger_icon_colors();
    assert_color_eq(icon_color(&rt, "act-delete"), k.c.icon_muted, "danger rest");
    let (dx, dy) = rt.find("act-delete").expect("act-delete");
    rt.pointer_move(dx, dy);
    rt.frame(0.3);
    assert_color_eq(icon_color(&rt, "act-delete"), danger_ink, "danger hover");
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

#[derive(Default)]
struct ProfileState {
    touch: bool,
}

fn profiles_view(s: &ProfileState, _: &mut Cx<ProfileState>) -> El {
    layout::with_touch_controls(s.touch, || {
        layout::with_appearance(true, || {
            let build = |key: &'static str, profile: IconButtonProfile| {
                IconButton::action(&PLUS, key)
                    .profile(profile)
                    .key(key)
                    .on_press_tx(|_: &mut ProfileState, _| {})
                    .build_for(true)
            };
            col()
                .child(build("p-row", IconButtonProfile::RowInline))
                .child(build("p-compact", IconButtonProfile::Compact))
                .child(build("p-compact-b", IconButtonProfile::CompactBordered))
                .child(build("p-toolbar", IconButtonProfile::Toolbar))
                .child(build("p-canvas", IconButtonProfile::CanvasToolbar))
                .child(build("p-control", IconButtonProfile::ControlToolbar))
                .child(build(
                    "p-header",
                    IconButtonProfile::Header { touch: s.touch },
                ))
                .child(build("p-window", IconButtonProfile::Window))
        })
    })
}

#[test]
fn icon_button_profiles_align_desktop_and_touch_targets() {
    let t = tokens(true);
    let touch_target = t.length(Length::TouchTarget).px();

    let mut desktop = Runtime::new(
        ProfileState { touch: false },
        profiles_view,
        (200.0, 400.0),
        Env::new(true, 1.0),
    );
    desktop.frame(0.0);
    let rect_of = |rt: &Runtime<ProfileState>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
            .rect
    };

    assert_eq!(rect_of(&desktop, "p-row")[2], 20.0);
    assert_eq!(rect_of(&desktop, "p-compact")[2], 24.0);
    assert_eq!(rect_of(&desktop, "p-compact-b")[2], 24.0);
    assert_eq!(rect_of(&desktop, "p-toolbar")[2], 26.0);
    assert_eq!(rect_of(&desktop, "p-canvas")[2], 26.0);
    assert_eq!(rect_of(&desktop, "p-control")[2], 28.0);
    assert_eq!(rect_of(&desktop, "p-header")[2], 28.0);
    assert_eq!(rect_of(&desktop, "p-window")[2], 24.0);

    let mut touch = Runtime::new(
        ProfileState { touch: true },
        profiles_view,
        (200.0, 400.0),
        Env::new(true, 1.0),
    );
    touch.frame(0.0);
    assert_eq!(rect_of(&touch, "p-compact")[2], touch_target);
    assert_eq!(rect_of(&touch, "p-compact-b")[2], touch_target);
    assert_eq!(rect_of(&touch, "p-window")[2], touch_target);
    assert_eq!(
        rect_of(&touch, "p-header")[2],
        t.length(Length::TouchCompact).px()
    );
}

#[test]
fn mission_task_row_stretches_dependency_rail_to_full_row_height() {
    fn view(_: &(), cx: &mut Cx<()>) -> El {
        layout::render(cx, |_| {
            let rail = crate::missions::RowRail {
                width: crate::missions::MISSION_GRAPH_WIDTH,
                lanes: vec![crate::missions::RailLane {
                    x: crate::missions::FIRST_LANE,
                    span: crate::missions::RailVertical::Through,
                }],
                horizontal_from: Some(crate::missions::FIRST_LANE),
                omitted_up: false,
                omitted_down: false,
            };
            let gutter = crate::missions::task_rail_gutter("task-rail".into(), &rail, false);
            col().w(360.0).child(crate::missions::task_row(
                "task-row".into(),
                "task-select".into(),
                false,
                false,
                &crate::missions::CHECK,
                crate::missions::StatusTone::Completed,
                "Task title",
                "Completed",
                Some(gutter),
                None,
                |_: &mut (), _| {},
            ))
        })
    }

    let mut rt = Runtime::new((), view, (360.0, 120.0), Env::new(true, 1.0));
    rt.frame(0.0);
    let els = rt.elements();
    let row_el = els
        .iter()
        .find(|e| e.key.as_deref() == Some("task-row"))
        .expect("task-row");
    let rail_el = els
        .iter()
        .find(|e| e.key.as_deref() == Some("task-rail"))
        .expect("task-rail");
    assert!(
        rail_el.rect[3] >= 37.0,
        "task_rail_gutter must stretch to full row height, got {:?}",
        rail_el.rect
    );
    assert!(
        (rail_el.rect[1] - row_el.rect[1]).abs() <= 0.5
            && (rail_el.rect[3] - row_el.rect[3]).abs() <= 0.5,
        "rail must span exact row vertical bounds: row={:?} rail={:?}",
        row_el.rect,
        rail_el.rect
    );
    let rail_prefix = format!("{}/", rail_el.path);
    let through = els
        .iter()
        .find(|e| e.path.starts_with(&rail_prefix) && e.rect[2] <= 1.5)
        .expect("vertical Through lane segment");
    assert!(
        through.rect[3] >= 37.0,
        "Through rail segment must span full row height, got {:?}",
        through.rect
    );
}
