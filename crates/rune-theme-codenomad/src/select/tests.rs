use super::*;
use rune::{Env, Key, KeyEvent, Mods, Runtime, col};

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
