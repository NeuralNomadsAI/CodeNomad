use super::*;
use rune::{
    Cx, Env, Key, KeyEvent, Mods, Runtime, col,
    render::{KIND_GLYPH, KIND_INSET, KIND_RECT},
};
use rune_kit::{ComboboxOption, ComboboxState};
use std::f32::consts::PI;

#[test]
fn select_trigger_uses_surface_control_inset_ring_and_rotating_chevron() {
    #[derive(Default)]
    struct State {
        open: bool,
        dark: bool,
    }
    for dark in [false, true] {
        let mut rt = Runtime::new(
            State { open: false, dark },
            |s, cx| {
                layout::render_with_dark(cx, s.dark, |_| {
                    let mut layers = Vec::new();
                    let trigger = Select::new("demo", &["Alpha", "Beta"])
                        .label("Demo")
                        .current(Some("Alpha"))
                        .open(s.open)
                        .on_toggle(|s: &mut State| s.open = !s.open)
                        .on_close(|s: &mut State| s.open = false)
                        .on_choose(|s: &mut State, _, _| s.open = false)
                        .build(&mut layers);
                    col().w(320.0).h(240.0).child(trigger).children(layers)
                })
            },
            (320.0, 240.0),
            Env::new(dark, 1.0),
        );
        rt.set_system_reduced_motion(true);
        rt.frame(0.0);
        let t = tokens(dark);
        let trigger = rt
            .elements()
            .into_iter()
            .find(|n| n.key.as_deref() == Some("demo-trigger"))
            .expect("demo-trigger");
        assert_eq!(trigger.fill, t.color("surface-control"));
        assert_eq!(trigger.border_color, None);
        let inset_borders = rt
            .instances
            .iter()
            .filter(|inst| {
                inst.params[1] == KIND_INSET
                    && (inst.params[0] - 1.0).abs() < 0.01
                    && inst.fill[3] > 0.0
                    && (0..4).all(|i| (inst.rect[i] - trigger.rect[i]).abs() <= 1.0)
            })
            .count();
        assert_eq!(inset_borders, 1);
        let outer_border = rt.instances.iter().any(|inst| {
            inst.params[1] == KIND_RECT
                && inst.params[0] > 0.0
                && inst.border[3] > 0.0
                && (0..4).all(|i| (inst.rect[i] - trigger.rect[i]).abs() <= 1.0)
        });
        assert!(!outer_border);

        assert!(
            rt.instances
                .iter()
                .filter(|q| q.params[1] == KIND_GLYPH)
                .all(|q| q.params[0].abs() < 1e-4),
            "closed chevron must mount at 0 rad"
        );

        rt.update(|s, _| s.open = true);
        rt.frame(0.02);
        assert!(
            rt.instances
                .iter()
                .any(|q| q.params[1] == KIND_GLYPH && (q.params[0] - PI).abs() < 1e-4),
            "open chevron must rotate to PI rad"
        );

        let overlay = rt
            .elements()
            .into_iter()
            .find(|n| n.key.as_deref() == Some("demo-content"))
            .expect("demo-content");
        assert_eq!(overlay.fill, t.color("surface-overlay"));
    }
}

#[test]
fn select_supports_disabled_options_keyboard_nav_and_escape_focus_return() {
    #[derive(Default)]
    struct State {
        open: bool,
        chosen: String,
    }
    const OPTIONS: [&str; 3] = ["First", "Unavailable", "Third"];
    let mut rt = Runtime::new(
        State {
            open: false,
            chosen: "First".into(),
        },
        |s, cx| {
            layout::render(cx, |_| {
                let mut layers = Vec::new();
                let trigger = Select::new("pick", &OPTIONS)
                    .label("Choice")
                    .current(Some(&s.chosen))
                    .disabled_options(&[false, true, false])
                    .open(s.open)
                    .on_toggle(|s: &mut State| s.open = !s.open)
                    .on_close(|s: &mut State| s.open = false)
                    .on_choose(|s: &mut State, v, _| {
                        s.chosen = v.to_owned();
                        s.open = false;
                    })
                    .build(&mut layers);
                col().w(320.0).h(240.0).child(trigger).children(layers)
            })
        },
        (320.0, 240.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("pick-trigger", true));
    rt.frame(0.02);

    rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert!(rt.state.open);
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("option0")));

    // Down skips disabled option1 and moves straight to option2.
    rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    });
    rt.frame(0.02);
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("option2")));

    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert!(!rt.state.open);
    assert_eq!(rt.state.chosen, "First");
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("pick-trigger")));
}

#[test]
fn select_with_disabled_reason_stays_reachable_and_inert() {
    #[derive(Default)]
    struct State {
        toggles: usize,
        chooses: usize,
    }
    let mut rt = Runtime::new(
        State::default(),
        |_, cx| {
            layout::render(cx, |_| {
                let mut layers = Vec::new();
                let trigger = Select::new("native-scope", &["Global"])
                    .label("Scope")
                    .current(Some("Global"))
                    .disabled_reason("Global only for native integrations")
                    .on_toggle(|s: &mut State| s.toggles += 1)
                    .on_choose(|s: &mut State, _, _| s.chooses += 1)
                    .build(&mut layers);
                col().w(320.0).h(120.0).child(trigger).children(layers)
            })
        },
        (320.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("Global only for native integrations"),
        "{tree}"
    );
    let (x, y) = rt.find("native-scope-trigger").expect("trigger");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    rt.update(|_, tx| tx.focus("native-scope-trigger", true));
    rt.frame(0.02);
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("native-scope-trigger")));
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(rt.state.toggles, 0);
    assert_eq!(rt.state.chooses, 0);
}

#[test]
fn combobox_uses_shared_field_trigger_and_overlay_surface() {
    fn view(state: &ComboboxState, cx: &mut Cx<ComboboxState>) -> El {
        layout::render(cx, |_| {
            let mut layers = Vec::new();
            let options = [
                ComboboxOption::new("a", "Alpha"),
                ComboboxOption::new("b", "Beta"),
            ];
            let trigger = combobox(
                "combo",
                "Alias",
                "Search aliases",
                state,
                &options,
                |s: &mut ComboboxState| s,
            )
            .build(&kit(layout::dark()), &mut layers);
            col().w(320.0).h(240.0).child(trigger).children(layers)
        })
    }
    let mut rt = Runtime::new(
        ComboboxState::default(),
        view,
        (320.0, 240.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let t = tokens(true);
    let value_trigger = rt
        .elements()
        .into_iter()
        .find(|n| n.key.as_deref() == Some("combo-value-trigger"))
        .expect("combo-value-trigger");
    assert_eq!(value_trigger.fill, t.color("surface-control"));
    assert_eq!(value_trigger.border_color, None);
}
