use super::*;
use crate::web_preview::{ViewportIcon, viewport_picker};
use rune::rune_json::Value;
use rune::{Direction, Env, Key, KeyEvent, Mods, Runtime, col};
use rune_kit::{ComboboxOption, ComboboxState};

fn find_a11y<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    if v["key"] == key {
        return Some(v);
    }
    v["children"]
        .as_array()?
        .iter()
        .find_map(|c| find_a11y(c, key))
}

fn has_state(node: &Value, state: &str) -> bool {
    node["states"]
        .as_array()
        .is_some_and(|arr| arr.iter().any(|s| s == state))
}

fn focused_key<S: 'static>(rt: &mut Runtime<S>) -> Option<String> {
    let mut out = None;
    rt.update(|_, tx| out = tx.focused().map(str::to_owned));
    out
}

fn press_key<S: 'static>(rt: &mut Runtime<S>, key: Key, mods: Mods) {
    let ev = KeyEvent { key, mods };
    rt.key(ev.clone());
    rt.frame(0.02);
    rt.key_up(ev);
    rt.frame(0.02);
}

fn click_key<S: 'static>(rt: &mut Runtime<S>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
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
fn select_chooses_by_stable_id_and_preserves_selection_across_refreshes() {
    struct State {
        select: SelectState,
        options: Vec<(&'static str, &'static str, bool)>,
        chosen: String,
    }

    let mut rt = Runtime::new(
        State {
            select: SelectState::default(),
            options: vec![
                ("pool-a", "Fast", false),
                ("pool-b", "Fast", false),
                ("pool-c", "Balanced", true),
                ("pool-d", "Archive", false),
            ],
            chosen: "pool-b".into(),
        },
        |s, cx| {
            layout::render(cx, |_| {
                let mut layers = Vec::new();
                let items = s
                    .options
                    .iter()
                    .map(|&(id, label, disabled)| SelectOption::new(id, label).disabled(disabled));
                let trigger = Select::options("storage", items)
                    .label("Storage")
                    .current(Some(&s.chosen))
                    .open_state(&s.select, |s: &mut State| &mut s.select)
                    .on_choose(|s: &mut State, id, _| s.chosen = id.to_owned())
                    .build(&mut layers);
                layout::with_overlays(col().w(360.0).h(260.0).child(trigger), layers)
            })
        },
        (360.0, 260.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let closed = rt.accessibility_json();
    let trigger = find_a11y(&closed, "storage-trigger").expect("trigger");
    assert_eq!(trigger["role"], "combo-box");
    assert_eq!(trigger["name"], "Storage");
    assert_eq!(trigger["value"], "Fast");
    assert_eq!(trigger["hasPopup"], "listbox");
    assert!(has_state(trigger, "collapsed"));

    rt.update(|_, tx| tx.focus("storage-trigger", true));
    rt.frame(0.02);
    press_key(&mut rt, Key::Enter, Mods::default());
    assert!(rt.state.select.is_open());
    assert_eq!(focused_key(&mut rt).as_deref(), Some("option1"));

    let opened = rt.accessibility_json();
    let open_trigger = find_a11y(&opened, "storage-trigger").expect("open trigger");
    assert!(has_state(open_trigger, "expanded"));
    assert_eq!(
        open_trigger["controls"],
        rune::rune_json::json!(["storage-content"])
    );
    let listbox = find_a11y(&opened, "storage-content").expect("listbox");
    assert_eq!(listbox["role"], "list-box");
    assert!(!has_state(
        find_a11y(&opened, "option0").expect("pool-a"),
        "selected"
    ));
    assert!(has_state(
        find_a11y(&opened, "option1").expect("pool-b"),
        "selected"
    ));
    assert!(has_state(
        find_a11y(&opened, "option2").expect("pool-c"),
        "disabled"
    ));

    // Close, refresh/reorder options so "pool-b" moves to index 2, and confirm ID selection sticks.
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.select.is_open());
    assert_eq!(focused_key(&mut rt).as_deref(), Some("storage-trigger"));

    rt.update(|s, _| {
        s.options = vec![
            ("pool-z", "Zero", false),
            ("pool-a", "Fast", false),
            ("pool-b", "Fast", false),
            ("pool-c", "Balanced", true),
            ("pool-d", "Archive", false),
        ];
    });
    rt.frame(0.02);
    let refreshed = rt.accessibility_json();
    assert_eq!(
        find_a11y(&refreshed, "storage-trigger").expect("trigger")["value"],
        "Fast"
    );

    // Reopen with Down -> focuses moved "pool-b" at option2; Down skips disabled option3 -> option4.
    press_key(&mut rt, Key::Down, Mods::default());
    assert!(rt.state.select.is_open());
    assert_eq!(focused_key(&mut rt).as_deref(), Some("option2"));
    let reopened = rt.accessibility_json();
    assert!(has_state(
        find_a11y(&reopened, "option2").expect("moved pool-b"),
        "selected"
    ));
    assert!(!has_state(
        find_a11y(&reopened, "option1").expect("pool-a"),
        "selected"
    ));

    press_key(&mut rt, Key::Down, Mods::default());
    assert_eq!(focused_key(&mut rt).as_deref(), Some("option4"));
    press_key(&mut rt, Key::Enter, Mods::default());
    assert!(!rt.state.select.is_open());
    assert_eq!(rt.state.chosen, "pool-d");
    assert_eq!(focused_key(&mut rt).as_deref(), Some("storage-trigger"));
    assert_eq!(
        find_a11y(&rt.accessibility_json(), "storage-trigger").expect("trigger")["value"],
        "Archive"
    );
}

#[test]
fn stepping_picker_skips_disabled_clamps_and_opens_with_alt_down() {
    #[derive(Default)]
    struct State {
        open: bool,
        selected: usize,
        chooses: Vec<String>,
    }
    const OPTIONS: [&str; 3] = ["First", "Blocked", "Third"];

    let mut rt = Runtime::new(
        State::default(),
        |s, cx| {
            layout::render(cx, |_| {
                let mut layers = Vec::new();
                let picker = crate::settings::stepping_picker("step-dis", "Choice", &OPTIONS)
                    .current(Some(OPTIONS[s.selected]))
                    .disabled_options(&[false, true, false])
                    .open(s.open)
                    .on_toggle(|s: &mut State| s.open = !s.open)
                    .on_close(|s: &mut State| s.open = false)
                    .on_choose_index(|s: &mut State, index, value, _| {
                        s.open = false;
                        s.selected = index;
                        s.chooses.push(value.to_owned());
                    });
                let trigger = crate::settings::build_picker(picker, &mut layers);
                layout::with_overlays(col().w(360.0).h(240.0).child(trigger), layers)
            })
        },
        (360.0, 240.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("step-dis-trigger", true));
    rt.frame(0.02);

    // Closed Down skips disabled option1 and jumps to Third without opening.
    press_key(&mut rt, Key::Down, Mods::default());
    assert!(!rt.state.open);
    assert_eq!(rt.state.selected, 2);
    assert_eq!(rt.state.chooses, ["Third"]);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("step-dis-trigger"));

    // Clamping at end neither re-fires on_choose nor opens.
    press_key(&mut rt, Key::Down, Mods::default());
    assert!(!rt.state.open);
    assert_eq!(rt.state.selected, 2);
    assert_eq!(rt.state.chooses, ["Third"]);

    // Closed Up skips disabled option1 back to First and clamps there.
    press_key(&mut rt, Key::Up, Mods::default());
    assert!(!rt.state.open);
    assert_eq!(rt.state.selected, 0);
    assert_eq!(rt.state.chooses, ["Third", "First"]);
    press_key(&mut rt, Key::Up, Mods::default());
    assert_eq!(rt.state.chooses, ["Third", "First"]);

    // Alt+Down opens the listbox on the selected option; Escape returns focus to trigger.
    press_key(
        &mut rt,
        Key::Down,
        Mods {
            alt: true,
            ..Default::default()
        },
    );
    assert!(rt.state.open);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("option0"));

    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.open);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("step-dis-trigger"));
}

#[test]
fn select_inside_modal_dialog_isolates_escape_selection_and_focus_return() {
    struct State {
        dialog_open: bool,
        select_open: bool,
        chosen: String,
    }
    const OPTIONS: [&str; 2] = ["Alpha", "Beta"];

    let mut rt = Runtime::new(
        State {
            dialog_open: true,
            select_open: false,
            chosen: "Alpha".into(),
        },
        |s, cx| {
            layout::render(cx, |_| {
                let mut layers = Vec::new();
                if s.dialog_open {
                    let mut picker_layers = Vec::new();
                    let picker = Select::new("modal-pick", &OPTIONS)
                        .label("Method")
                        .current(Some(&s.chosen))
                        .open(s.select_open)
                        .on_toggle(|s: &mut State| s.select_open = !s.select_open)
                        .on_close(|s: &mut State| s.select_open = false)
                        .on_choose(|s: &mut State, v, _| {
                            s.chosen = v.to_owned();
                            s.select_open = false;
                        })
                        .build(&mut picker_layers);
                    let close_btn = crate::window_control::close_button(
                        crate::window_control::CloseKind::Window,
                        "Close",
                        |s: &mut State, _| s.dialog_open = false,
                    )
                    .key("test-modal-close");
                    layers.push(crate::settings::modal_dialog(
                        "test-modal-dialog",
                        "Settings dialog",
                        close_btn,
                        picker,
                        Some("outer-open"),
                        |s: &mut State, _| s.dialog_open = false,
                    ));
                    layers.extend(picker_layers);
                }
                let root = col().w(640.0).h(480.0).child(
                    layout::button("Open", false, |s: &mut State| s.dialog_open = true)
                        .key("outer-open"),
                );
                layout::with_overlays(root, layers)
            })
        },
        (640.0, 480.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    click_key(&mut rt, "modal-pick-trigger");
    assert!(rt.state.select_open);
    assert!(rt.state.dialog_open);
    let opt = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("option1"))
        .expect("option1 mounted");
    assert!(!opt.inert);

    // First Escape closes only the inner Select and returns focus to its trigger inside the dialog.
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.select_open);
    assert!(rt.state.dialog_open);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("modal-pick-trigger"));

    // Keyboard open, navigate, and Enter choose inside the modal without dismissing the dialog.
    press_key(&mut rt, Key::Down, Mods::default());
    assert!(rt.state.select_open);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("option0"));
    press_key(&mut rt, Key::Down, Mods::default());
    assert_eq!(focused_key(&mut rt).as_deref(), Some("option1"));
    press_key(&mut rt, Key::Enter, Mods::default());
    assert!(!rt.state.select_open);
    assert!(rt.state.dialog_open);
    assert_eq!(rt.state.chosen, "Beta");
    assert_eq!(focused_key(&mut rt).as_deref(), Some("modal-pick-trigger"));

    // Second Escape closes the enclosing modal dialog.
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.dialog_open);
}

#[test]
fn combobox_filters_skips_disabled_preserves_selection_on_refresh_and_works_inside_modal() {
    struct State {
        dialog_open: bool,
        combo: ComboboxState,
        options: Vec<ComboboxOption>,
        chosen: Option<String>,
    }

    let mut rt = Runtime::new(
        State {
            dialog_open: true,
            combo: ComboboxState::default(),
            options: vec![
                ComboboxOption::new("prod-a", "Prod A"),
                ComboboxOption::new("prod-b", "Prod B").disabled(true),
                ComboboxOption::new("prod-c", "Prod C"),
                ComboboxOption::new("staging", "Staging"),
            ],
            chosen: Some("prod-c".into()),
        },
        |s, cx| {
            layout::render(cx, |_| {
                let mut layers = Vec::new();
                if s.dialog_open {
                    let mut combo_layers = Vec::new();
                    let combo = combobox(
                        "ssh-alias",
                        "SSH aliases",
                        "Search aliases",
                        &s.combo,
                        &s.options,
                        |s: &mut State| &mut s.combo,
                    )
                    .current(s.chosen.as_deref())
                    .placeholder("Pick alias")
                    .on_choose(|s: &mut State, id, _| s.chosen = Some(id.to_owned()))
                    .build_in(&mut combo_layers);
                    let close_btn = crate::window_control::close_button(
                        crate::window_control::CloseKind::Window,
                        "Close",
                        |s: &mut State, _| s.dialog_open = false,
                    )
                    .key("combo-modal-close");
                    layers.push(crate::settings::modal_dialog(
                        "combo-modal-dialog",
                        "Server editor",
                        close_btn,
                        combo,
                        Some("combo-modal-opener"),
                        |s: &mut State, _| s.dialog_open = false,
                    ));
                    layers.extend(combo_layers);
                }
                let root = col().w(640.0).h(480.0).child(
                    layout::button("Open", false, |s: &mut State| s.dialog_open = true)
                        .key("combo-modal-opener"),
                );
                layout::with_overlays(root, layers)
            })
        },
        (640.0, 480.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let initial = rt.accessibility_json();
    let trigger = find_a11y(&initial, "ssh-alias-value-trigger").expect("combobox trigger");
    assert_eq!(trigger["role"], "combo-box");
    assert_eq!(trigger["value"], "Prod C");

    // Refresh/reorder options -> selection stays bound to "prod-c" by ID.
    rt.update(|s, _| {
        s.options = vec![
            ComboboxOption::new("dev", "Development"),
            ComboboxOption::new("prod-a", "Prod A"),
            ComboboxOption::new("prod-b", "Prod B").disabled(true),
            ComboboxOption::new("prod-c", "Prod C"),
            ComboboxOption::new("staging", "Staging"),
        ];
    });
    rt.frame(0.02);
    assert_eq!(
        find_a11y(&rt.accessibility_json(), "ssh-alias-value-trigger").expect("trigger")["value"],
        "Prod C"
    );

    click_key(&mut rt, "ssh-alias-value-trigger");
    assert!(rt.state.combo.is_open());
    assert!(rt.state.combo.search().focused);
    assert!(rt.state.dialog_open);
    let open_tree = rt.accessibility_json();
    assert!(has_state(
        find_a11y(&open_tree, "ssh-alias-option-prod-b").expect("disabled option"),
        "disabled"
    ));

    // Typing filters out non-matching entries and Down skips the disabled "prod-b" row.
    press_key(&mut rt, Key::Text("prod".into()), Mods::default());
    let keys: Vec<String> = rt.elements().into_iter().filter_map(|e| e.key).collect();
    assert!(keys.iter().any(|k| k == "ssh-alias-option-prod-a"));
    assert!(keys.iter().any(|k| k == "ssh-alias-option-prod-c"));
    assert!(!keys.iter().any(|k| k == "ssh-alias-option-staging"));
    assert!(!keys.iter().any(|k| k == "ssh-alias-option-dev"));

    press_key(&mut rt, Key::Down, Mods::default());
    assert_eq!(rt.state.combo.active(), Some("prod-c"));

    // Escape closes only the combobox, keeping the outer modal open and returning focus to trigger.
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.combo.is_open());
    assert!(rt.state.dialog_open);
    assert_eq!(
        focused_key(&mut rt).as_deref(),
        Some("ssh-alias-value-trigger")
    );

    // Reopen, filter to "prod a", and commit with Enter.
    click_key(&mut rt, "ssh-alias-value-trigger");
    assert!(rt.state.combo.is_open());
    press_key(&mut rt, Key::Text("prod a".into()), Mods::default());
    press_key(&mut rt, Key::Enter, Mods::default());
    assert!(!rt.state.combo.is_open());
    assert!(rt.state.dialog_open);
    assert_eq!(rt.state.chosen.as_deref(), Some("prod-a"));
    assert_eq!(
        find_a11y(&rt.accessibility_json(), "ssh-alias-value-trigger").expect("trigger")["value"],
        "Prod A"
    );
}

#[test]
fn web_preview_viewport_picker_unifies_select_aria_keyboard_and_rtl() {
    struct State {
        open: bool,
        selected: usize,
        rtl: bool,
    }
    const LABELS: [&str; 3] = ["Responsive", "Desktop", "Tablet"];

    let mut rt = Runtime::new(
        State {
            open: false,
            selected: 1,
            rtl: false,
        },
        |s, cx| {
            layout::render(cx, |_| {
                let mut layers = Vec::new();
                let trigger = viewport_picker(
                    "Viewport",
                    "Emulates viewport",
                    &LABELS,
                    (LABELS[s.selected], ViewportIcon::Desktop),
                    s.open,
                    |s: &mut State, _| s.open = !s.open,
                    |s: &mut State, _| s.open = false,
                    |s: &mut State, label, _| {
                        if let Some(i) = LABELS.iter().position(|&l| l == label) {
                            s.selected = i;
                        }
                        s.open = false;
                    },
                    None,
                );
                if s.open {
                    let _ = viewport_picker(
                        "Viewport",
                        "Emulates viewport",
                        &LABELS,
                        (LABELS[s.selected], ViewportIcon::Desktop),
                        true,
                        |s: &mut State, _| s.open = !s.open,
                        |s: &mut State, _| s.open = false,
                        |s: &mut State, label, _| {
                            if let Some(i) = LABELS.iter().position(|&l| l == label) {
                                s.selected = i;
                            }
                            s.open = false;
                        },
                        Some(&mut layers),
                    );
                }
                let root = layout::with_overlays(col().w(400.0).h(260.0).child(trigger), layers);
                if s.rtl {
                    root.dir(Direction::Rtl)
                } else {
                    root
                }
            })
        },
        (400.0, 260.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let closed = rt.accessibility_json();
    let trigger =
        find_a11y(&closed, "web-preview-viewport-picker-trigger").expect("viewport trigger");
    assert_eq!(trigger["role"], "combo-box");
    assert_eq!(trigger["name"], "Viewport");
    assert_eq!(trigger["value"], "Desktop");
    assert_eq!(trigger["hasPopup"], "listbox");
    assert!(has_state(trigger, "collapsed"));

    rt.update(|_, tx| tx.focus("web-preview-viewport-picker-trigger", true));
    rt.frame(0.02);
    press_key(&mut rt, Key::Enter, Mods::default());
    assert!(rt.state.open);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("option1"));
    let opened = rt.accessibility_json();
    let open_trigger =
        find_a11y(&opened, "web-preview-viewport-picker-trigger").expect("open viewport trigger");
    assert!(has_state(open_trigger, "expanded"));
    assert_eq!(
        open_trigger["controls"],
        rune::rune_json::json!(["web-preview-viewport-picker-content"])
    );
    assert_eq!(
        find_a11y(&opened, "web-preview-viewport-picker-content").expect("listbox")["role"],
        "list-box"
    );

    press_key(&mut rt, Key::Down, Mods::default());
    assert_eq!(focused_key(&mut rt).as_deref(), Some("option2"));
    press_key(&mut rt, Key::Enter, Mods::default());
    assert!(!rt.state.open);
    assert_eq!(rt.state.selected, 2);
    assert_eq!(
        focused_key(&mut rt).as_deref(),
        Some("web-preview-viewport-picker-trigger")
    );
    assert_eq!(
        find_a11y(
            &rt.accessibility_json(),
            "web-preview-viewport-picker-trigger"
        )
        .expect("trigger")["value"],
        "Tablet"
    );

    // RTL open + Escape preserves selection and returns focus to the trigger.
    rt.update(|s, _| s.rtl = true);
    rt.frame(0.02);
    press_key(&mut rt, Key::Down, Mods::default());
    assert!(rt.state.open);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("option2"));
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.open);
    assert_eq!(rt.state.selected, 2);
    assert_eq!(
        focused_key(&mut rt).as_deref(),
        Some("web-preview-viewport-picker-trigger")
    );
}
