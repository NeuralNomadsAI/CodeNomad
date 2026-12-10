use crate::{
    info_trigger,
    layout::{self, Layout},
    settings as chrome,
};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, col};
use serde_json::{Value, json};

fn mirror_items<S: 'static>(rt: &Runtime<S>) -> Vec<Value> {
    serde_json::from_str(&rt.a11y_json()).expect("valid web mirror a11y json")
}

#[derive(Default)]
struct CompactBarState {
    open: bool,
    section: &'static str,
}

fn compact_bar_view(s: &CompactBarState, cx: &mut Cx<CompactBarState>) -> El {
    layout::render(cx, |_| {
        let mut layers = Vec::new();
        let bar = chrome::compact_bar(
            "Settings sections",
            s.section,
            match s.section {
                "settings-general" => "General",
                "settings-providers" => "Providers",
                _ => "Info",
            },
            s.open,
            [
                (
                    "settings-general",
                    "General",
                    s.section == "settings-general",
                ),
                (
                    "settings-providers",
                    "Providers",
                    s.section == "settings-providers",
                ),
                ("settings-info", "Info", s.section == "settings-info"),
            ],
            "Close settings",
            true,
            &mut layers,
            |s: &mut CompactBarState, tx| {
                s.open = !s.open;
                if s.open {
                    tx.focus(s.section, true);
                }
            },
            |s: &mut CompactBarState, _| s.open = false,
            |s: &mut CompactBarState, key, _| {
                s.section = key;
                s.open = false;
            },
            |_, _| {},
        );
        chrome::narrow_frame(chrome::narrow_pane("general", bar, [col()]), layers)
    })
}

#[test]
fn compact_bar_exposes_combobox_and_selected_option_a11y_states() {
    let mut rt = Runtime::new(
        CompactBarState {
            open: false,
            section: "settings-general",
        },
        compact_bar_view,
        (411.0, 480.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let closed = mirror_items(&rt);
    let trigger = closed
        .iter()
        .find(|item| item["o"] == "combobox" && item["t"] == "Settings sections")
        .unwrap_or_else(|| panic!("missing compact bar combobox: {}", rt.a11y_json()));
    assert_eq!(trigger["x"], json!(false));
    assert_eq!(trigger["hp"], json!("listbox"));

    let (x, y) = rt
        .find("settings-section-picker-trigger")
        .expect("picker trigger hit target");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(rt.state.open, "pressing trigger opens section picker");

    let open = mirror_items(&rt);
    assert!(
        open.iter()
            .any(|item| item["o"] == "listbox" && item["t"] == "Settings sections"),
        "open modal picker must expose its listbox: {}",
        rt.a11y_json()
    );

    let general = open
        .iter()
        .find(|item| item["o"] == "option" && item["t"] == "General")
        .unwrap_or_else(|| panic!("missing General option: {}", rt.a11y_json()));
    let providers = open
        .iter()
        .find(|item| item["o"] == "option" && item["t"] == "Providers")
        .unwrap_or_else(|| panic!("missing Providers option: {}", rt.a11y_json()));
    assert_eq!(general["se"], json!(true));
    assert_eq!(providers["se"], json!(false));

    // Keyboard Down + Enter selects Providers and closes the picker.
    for (step, key) in [Key::Down, Key::Enter].into_iter().enumerate() {
        rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        rt.frame(0.04 + (step as f64) * 0.02);
    }
    assert_eq!(rt.state.section, "settings-providers");
    assert!(!rt.state.open);
    let after = mirror_items(&rt);
    let trigger_after = after
        .iter()
        .find(|item| item["o"] == "combobox" && item["t"] == "Settings sections")
        .unwrap_or_else(|| {
            panic!(
                "missing closed combobox after selection: {}",
                rt.a11y_json()
            )
        });
    assert_eq!(trigger_after["x"], json!(false));
    assert_eq!(trigger_after["v"], json!("Providers"));
}

#[derive(Default)]
struct ControlsState {
    save_disabled: bool,
    saves: usize,
    tip_open: bool,
    wrap_on: bool,
    preset: usize,
}

fn controls_view(s: &ControlsState, cx: &mut Cx<ControlsState>) -> El {
    layout::render(cx, |_| {
        col()
            .full_width()
            .child(
                chrome::primary_action("Save", s.save_disabled, |s: &mut ControlsState| {
                    s.saves += 1;
                })
                .key("save-btn"),
            )
            .child(
                info_trigger::tip(
                    "More info",
                    "Extra details",
                    s.tip_open,
                    |s: &mut ControlsState| {
                        s.tip_open = !s.tip_open;
                    },
                )
                .key("info-btn"),
            )
            .child(
                crate::button::Button::secondary("Wrap")
                    .pressed(s.wrap_on)
                    .on_press(|s: &mut ControlsState| {
                        s.wrap_on = !s.wrap_on;
                    })
                    .key("wrap-btn")
                    .build(),
            )
            .child(chrome::preset_buttons(
                "Presets",
                &[("Compact", "Compact details"), ("Detailed", "All details")],
                Some(s.preset),
                "Active",
                "Disabled",
                false,
                2,
                |s: &mut ControlsState, index| s.preset = index,
            ))
    })
}

#[test]
fn settings_controls_expose_disabled_pressed_expanded_and_enter_activation() {
    let mut rt = Runtime::new(
        ControlsState {
            save_disabled: true,
            saves: 0,
            tip_open: false,
            wrap_on: true,
            preset: 0,
        },
        controls_view,
        (411.0, 480.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let initial = mirror_items(&rt);
    let save_disabled = initial
        .iter()
        .find(|item| item["k"] == "button" && item["t"] == "Save")
        .unwrap_or_else(|| panic!("missing disabled Save: {}", rt.a11y_json()));
    assert_eq!(save_disabled.get("dis"), Some(&json!(true)));

    let tip = initial
        .iter()
        .find(|item| item["k"] == "button" && item["t"] == "More info")
        .unwrap_or_else(|| panic!("missing info tip: {}", rt.a11y_json()));
    assert_eq!(tip["x"], json!(false));

    let wrap_pressed = initial
        .iter()
        .find(|item| item["k"] == "button" && item["t"] == "Wrap")
        .unwrap_or_else(|| panic!("missing Wrap toggle: {}", rt.a11y_json()));
    assert_eq!(wrap_pressed["pr"], json!("true"));

    let compact = initial
        .iter()
        .find(|item| item["o"] == "radio" && item["t"] == "Compact")
        .unwrap_or_else(|| panic!("missing Compact preset: {}", rt.a11y_json()));
    let detailed = initial
        .iter()
        .find(|item| item["o"] == "radio" && item["t"] == "Detailed")
        .unwrap_or_else(|| panic!("missing Detailed preset: {}", rt.a11y_json()));
    assert_eq!(compact["c"], json!("true"));
    assert_eq!(detailed["c"], json!("false"));

    // Enable Save, focus it, and activate via Enter; toggle info tip.
    rt.update(|s, tx| {
        s.save_disabled = false;
        s.tip_open = true;
        tx.focus("save-btn", true);
    });
    rt.frame(0.02);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(0.04);
    assert_eq!(rt.state.saves, 1, "Enter activates enabled primary_action");

    let updated = mirror_items(&rt);
    let save_enabled = updated
        .iter()
        .find(|item| item["k"] == "button" && item["t"] == "Save")
        .unwrap_or_else(|| panic!("missing enabled Save: {}", rt.a11y_json()));
    assert_ne!(save_enabled.get("dis"), Some(&json!(true)));

    let tip_open = updated
        .iter()
        .find(|item| item["k"] == "button" && item["t"] == "More info")
        .unwrap_or_else(|| panic!("missing open info tip: {}", rt.a11y_json()));
    assert_eq!(tip_open["x"], json!(true));
}
