use super::Panels;
use crate::{
    State, catalog::Project, gallery::shell::fixture, init, strings,
    test_ui::find_node as find_a11y, workspace,
};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, Tx};
use rune_theme_codenomad::shell::{CENTER_MIN, PANEL_DEFAULT, PANEL_MIN, default_right_panel};

impl Panels {
    pub(in crate::shell) fn measure_with_screen(
        &mut self,
        width: f32,
        height: f32,
        touch: bool,
        screen_portrait: Option<bool>,
        tx: &mut Tx,
    ) -> Option<usize> {
        self.measure_with_screen_and_overlay(width, height, touch, screen_portrait, false, tx)
    }
}

fn english(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("en", || crate::view(s, cx))
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn press_key(rt: &mut Runtime<State>, key: Key, shift: bool) {
    let ev = KeyEvent {
        key,
        mods: Mods {
            shift,
            ..Mods::default()
        },
    };
    rt.key(ev.clone());
    settle(rt);
    rt.key_up(ev);
}

fn panel_width(rt: &Runtime<State>, key: &str) -> f32 {
    rt.elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing panel {key}"))
        .rect[2]
}

fn project_runtime(size: (f32, f32)) -> Runtime<State> {
    let mut state = init();
    fixture(&mut state);
    state.phase = crate::Phase::Ready;
    let project = state.screen.launcher().unwrap().project.clone().unwrap();
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    state.workspace = Some(ui);
    workspace::opened(&mut state, &project);
    let mut rt = Runtime::new(state, english, size, Env::new(false, 1.0));
    settle(&mut rt);
    rt
}

#[test]
fn side_panel_splitters_expose_aria_orientation_range_and_keyboard_bounds() {
    let mut rt = project_runtime((1400.0, 900.0));
    let tree = rt.accessibility_json();

    let left_expected = PANEL_DEFAULT[0];
    let right_expected = default_right_panel(1400.0);
    let left_max = 1400.0 - CENTER_MIN - right_expected;
    let right_max = 1400.0 - CENTER_MIN - left_expected;

    for (key, value, min, max) in [
        (
            "sessions-panel-resize",
            left_expected,
            PANEL_MIN[0],
            left_max,
        ),
        (
            "right-panel-resize",
            right_expected,
            PANEL_MIN[1],
            right_max,
        ),
    ] {
        let node = find_a11y(&tree, key).unwrap_or_else(|| panic!("missing a11y node {key}"));
        assert_eq!(node["role"], "splitter", "{key}");
        assert_eq!(node["orientation"], "vertical", "{key}");
        assert_eq!(
            node["range"],
            rune::rune_json::json!([value, min, max, 8.0]),
            "{key}"
        );
        let actions = node["actions"].as_array().expect("splitter actions");
        for action in ["focus", "increment", "decrement", "set-value"] {
            assert!(
                actions.iter().any(|v| v == action),
                "{key} missing action {action}: {actions:?}"
            );
        }
    }

    // Left splitter: Right (+8), Shift+Right (+32), End (max), Home (reset to default).
    rt.update(|_, tx| tx.focus("sessions-panel-resize", true));
    settle(&mut rt);
    press_key(&mut rt, Key::Right, false);
    assert_eq!(panel_width(&rt, "sessions-panel"), left_expected + 8.0);
    press_key(&mut rt, Key::Right, true);
    assert_eq!(panel_width(&rt, "sessions-panel"), left_expected + 40.0);
    press_key(&mut rt, Key::End, false);
    assert_eq!(panel_width(&rt, "sessions-panel"), left_max);
    press_key(&mut rt, Key::Home, false);
    assert_eq!(panel_width(&rt, "sessions-panel"), left_expected);

    // Right splitter mirrors horizontal direction: Left widens, End jumps to max, Home resets.
    rt.update(|_, tx| tx.focus("right-panel-resize", true));
    settle(&mut rt);
    press_key(&mut rt, Key::Left, false);
    assert_eq!(panel_width(&rt, "right-panel"), right_expected + 8.0);
    press_key(&mut rt, Key::Left, true);
    assert_eq!(panel_width(&rt, "right-panel"), right_expected + 40.0);
    press_key(&mut rt, Key::End, false);
    assert_eq!(panel_width(&rt, "right-panel"), right_max);
    press_key(&mut rt, Key::Home, false);
    assert_eq!(panel_width(&rt, "right-panel"), right_expected);
}

#[test]
fn panel_drag_clamps_restores_on_escape_cancel_and_resets_on_double_click() {
    let mut rt = project_runtime((1400.0, 900.0));
    let right_default = default_right_panel(1400.0);
    let left_max = 1400.0 - CENTER_MIN - right_default;

    // Drag past maximum clamps to left_max (preserving CENTER_MIN).
    let (x, y) = rt.find("sessions-panel-resize").unwrap();
    rt.pointer_down(x, y);
    settle(&mut rt);
    rt.pointer_move(x + 400.0, y);
    settle(&mut rt);
    rt.pointer_up(x + 400.0, y);
    settle(&mut rt);
    assert_eq!(panel_width(&rt, "sessions-panel"), left_max);

    // Drag below minimum clamps to PANEL_MIN[0].
    let (x, y) = rt.find("sessions-panel-resize").unwrap();
    rt.pointer_down(x, y);
    settle(&mut rt);
    rt.pointer_move(x - 400.0, y);
    settle(&mut rt);
    rt.pointer_up(x - 400.0, y);
    settle(&mut rt);
    assert_eq!(panel_width(&rt, "sessions-panel"), PANEL_MIN[0]);

    // Escape mid-drag cancels and restores the pre-drag width.
    let (x, y) = rt.find("sessions-panel-resize").unwrap();
    rt.pointer_down(x, y);
    settle(&mut rt);
    rt.pointer_move(x + 120.0, y);
    settle(&mut rt);
    assert_eq!(panel_width(&rt, "sessions-panel"), PANEL_MIN[0] + 120.0);
    press_key(&mut rt, Key::Escape, false);
    assert_eq!(panel_width(&rt, "sessions-panel"), PANEL_MIN[0]);

    // Double-clicking the splitter resets back to PANEL_DEFAULT[0].
    let (x, y) = rt.find("sessions-panel-resize").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert_eq!(panel_width(&rt, "sessions-panel"), PANEL_DEFAULT[0]);
}

#[test]
fn wide_to_narrow_to_wide_preserves_custom_panel_widths_across_floating_drawer() {
    let mut rt = project_runtime((1400.0, 900.0));
    let right_before = panel_width(&rt, "right-panel");

    // Drag left panel +70 and right panel -120.
    let (lx, ly) = rt.find("sessions-panel-resize").unwrap();
    rt.pointer_down(lx, ly);
    settle(&mut rt);
    rt.pointer_move(lx + 70.0, ly);
    settle(&mut rt);
    rt.pointer_up(lx + 70.0, ly);
    settle(&mut rt);
    let custom_left = PANEL_DEFAULT[0] + 70.0;
    assert_eq!(panel_width(&rt, "sessions-panel"), custom_left);

    let (rx, ry) = rt.find("right-panel-resize").unwrap();
    rt.pointer_down(rx, ry);
    settle(&mut rt);
    rt.pointer_move(rx + 120.0, ry);
    settle(&mut rt);
    rt.pointer_up(rx + 120.0, ry);
    settle(&mut rt);
    let custom_right = right_before - 120.0;
    assert_eq!(panel_width(&rt, "right-panel"), custom_right);

    // Shrink to narrow (both docked panels hide), open & dismiss floating left drawer.
    rt.set_viewport((500.0, 900.0), 1.0);
    settle(&mut rt);
    assert!(rt.find("sessions-panel").is_none());
    assert!(rt.find("right-panel").is_none());

    click(&mut rt, "sessions-panel-toggle");
    assert!(rt.find("sessions-panel").is_some());
    assert!(
        rt.find("sessions-panel-resize").is_none(),
        "floating narrow drawer must not mount a docked resize splitter"
    );
    press_key(&mut rt, Key::Escape, false);
    assert!(rt.find("sessions-panel").is_none());

    // Widen back to desktop: both panels return with their exact custom widths.
    rt.set_viewport((1400.0, 900.0), 1.0);
    settle(&mut rt);
    assert_eq!(panel_width(&rt, "sessions-panel"), custom_left);
    assert_eq!(panel_width(&rt, "right-panel"), custom_right);
}

#[test]
fn switching_projects_preserves_persisted_widths_and_per_project_panels_after_narrow_trip() {
    let mut state = init();
    fixture(&mut state);
    state.phase = crate::Phase::Ready;
    let project_a = Project {
        id: "ws-a".into(),
        path: "/repo-a".into(),
        temporary: false,
    };
    let project_b = Project {
        id: "ws-b".into(),
        path: "/repo-b".into(),
        temporary: false,
    };
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    state.workspace = Some(ui);
    let mut rt = Runtime::new(state, english, (1400.0, 900.0), Env::new(false, 1.0));
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.set_project(Some(project_a.clone()));
        }
        workspace::opened(s, &project_a);
    });
    settle(&mut rt);

    // Project A: resize left to 380 and right to default - 80, then close right panel.
    let right_before = panel_width(&rt, "right-panel");
    let (lx, ly) = rt.find("sessions-panel-resize").unwrap();
    rt.pointer_down(lx, ly);
    settle(&mut rt);
    rt.pointer_move(lx + 40.0, ly);
    settle(&mut rt);
    rt.pointer_up(lx + 40.0, ly);
    settle(&mut rt);
    let left_a = PANEL_DEFAULT[0] + 40.0;
    assert_eq!(panel_width(&rt, "sessions-panel"), left_a);

    let (rx, ry) = rt.find("right-panel-resize").unwrap();
    rt.pointer_down(rx, ry);
    settle(&mut rt);
    rt.pointer_move(rx + 80.0, ry);
    settle(&mut rt);
    rt.pointer_up(rx + 80.0, ry);
    settle(&mut rt);
    let custom_right = right_before - 80.0;
    assert_eq!(panel_width(&rt, "right-panel"), custom_right);

    click(&mut rt, "right-panel-toggle");
    assert!(rt.find("right-panel").is_none());

    // Open Project B in a second tab: both panels open with shared custom widths.
    rt.update(|s, tx| workspace::new_tab(s, tx));
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.set_project(Some(project_b.clone()));
        }
        workspace::opened(s, &project_b);
    });
    settle(&mut rt);
    assert_eq!(panel_width(&rt, "sessions-panel"), left_a);
    assert_eq!(panel_width(&rt, "right-panel"), custom_right);

    // Resize left panel further in Project B (+40 -> 420), go narrow, switch back to Project A,
    // and widen again.
    let (lx, ly) = rt.find("sessions-panel-resize").unwrap();
    rt.pointer_down(lx, ly);
    settle(&mut rt);
    rt.pointer_move(lx + 40.0, ly);
    settle(&mut rt);
    rt.pointer_up(lx + 40.0, ly);
    settle(&mut rt);
    let left_b = left_a + 40.0;
    assert_eq!(panel_width(&rt, "sessions-panel"), left_b);

    rt.set_viewport((500.0, 900.0), 1.0);
    settle(&mut rt);
    assert!(rt.find("sessions-panel").is_none());
    assert!(rt.find("right-panel").is_none());

    rt.update(|s, tx| workspace::select_index(s, 0, tx));
    settle(&mut rt);
    rt.set_viewport((1400.0, 900.0), 1.0);
    settle(&mut rt);

    // Back in Project A: left panel keeps persisted width `left_b`, right panel stays closed.
    assert_eq!(panel_width(&rt, "sessions-panel"), left_b);
    assert!(rt.find("right-panel").is_none());

    // Switching back to Project B restores both panels at `(left_b, custom_right)`.
    rt.update(|s, tx| workspace::select_index(s, 1, tx));
    settle(&mut rt);
    assert_eq!(panel_width(&rt, "sessions-panel"), left_b);
    assert_eq!(panel_width(&rt, "right-panel"), custom_right);
}
