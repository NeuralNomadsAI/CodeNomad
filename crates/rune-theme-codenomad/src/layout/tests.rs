use super::*;
use crate::kit;

fn scroll_landscape_picker_and_pick_last<S: 'static>(
    rt: &mut rune::Runtime<S>,
    popover_key: &str,
    last_label: &str,
) {
    const DT: f64 = 1.0 / 60.0;
    rt.set_safe_area([24.0, 44.0, 28.0, 44.0]);
    for _ in 0..4 {
        rt.frame(DT);
    }
    let (scroll_x, scroll_y) = rt.find(popover_key).expect("picker popover");
    for _ in 0..10 {
        rt.wheel(scroll_x, scroll_y, -120.0);
        rt.frame(DT);
    }
    for _ in 0..60 {
        if !rt.frame(DT) {
            break;
        }
    }
    rt.click_by_role_in(popover_key, "option", last_label);
    assert!(rt.find(popover_key).is_none());
}

#[test]
fn safe_area_compact_section_picker_scrolls_and_selects_last_option_in_landscape() {
    #[derive(Default)]
    struct PickerState {
        open: bool,
        selected: &'static str,
    }
    const SECTIONS: [(&str, &str); 15] = [
        ("settings-general", "General"),
        ("settings-conversation", "Conversation"),
        ("settings-hotkeys", "Shortcuts"),
        ("settings-notifications", "Notifications"),
        ("settings-voice", "Voice"),
        ("settings-remote", "Remote"),
        ("settings-servers", "Servers"),
        ("settings-opencode", "OpenCode"),
        ("settings-providers", "Providers"),
        ("settings-missions", "Missions"),
        ("settings-stats", "Stats"),
        ("settings-sidecars", "SideCars"),
        ("settings-config-files", "Config Files"),
        ("settings-advanced", "Advanced"),
        ("settings-info", "Info"),
    ];
    fn view(s: &PickerState, cx: &mut rune::Cx<PickerState>) -> El {
        render(cx, |cx| {
            let mut layers = Vec::new();
            let bar = crate::settings::compact_bar_in(
                "Settings sections",
                s.selected,
                "General",
                s.open,
                SECTIONS
                    .into_iter()
                    .map(|(key, label)| (key, label, key == s.selected)),
                "Close",
                true,
                Some("embedded-preferences"),
                &mut layers,
                |s: &mut PickerState, _| s.open = !s.open,
                |s: &mut PickerState, _| s.open = false,
                |s: &mut PickerState, key, _| {
                    s.selected = key;
                    s.open = false;
                },
                |_: &mut PickerState, _| {},
            );
            let modal = crate::settings::embedded_narrow_frame(
                "Settings",
                crate::settings::narrow_pane("general", bar, [rune::el()]),
                layers,
                |s: &mut PickerState, _| s.open = false,
            );
            safe_area(cx, web_root(rune::el().w_full().h_full(), Some(modal), 0.0))
        })
    }
    let mut rt = rune::Runtime::new(
        PickerState {
            open: true,
            selected: "settings-general",
        },
        view,
        (844.0, 390.0),
        rune::Env::new(true, 1.0),
    );
    scroll_landscape_picker_and_pick_last(&mut rt, "settings-section-picker-popover", "Info");
    assert_eq!(rt.state.selected, "settings-info");
    assert!(!rt.state.open);
}

#[test]
fn safe_area_language_picker_scrolls_and_selects_last_option_in_landscape() {
    #[derive(Default)]
    struct LangState {
        open: bool,
        selected: &'static str,
    }
    fn view(s: &LangState, cx: &mut rune::Cx<LangState>) -> El {
        render(cx, |cx| {
            let mut layers = Vec::new();
            let labels: Vec<&str> = crate::catalogue::LANGUAGE_NAMES
                .iter()
                .map(|(_, name)| *name)
                .collect();
            let picker = crate::settings::build_language_picker_in(
                "locale",
                "Language",
                &labels,
                Some(s.selected),
                s.open,
                false,
                &mut layers,
                Some("embedded-preferences"),
                |s: &mut LangState| s.open = !s.open,
                |s: &mut LangState| s.open = false,
                |s: &mut LangState, chosen| {
                    s.selected = chosen;
                    s.open = false;
                },
            );
            let modal = crate::settings::embedded_narrow_frame(
                "Settings",
                crate::settings::narrow_pane("general", rune::el(), [picker]),
                layers,
                |s: &mut LangState, _| s.open = false,
            );
            safe_area(cx, web_root(rune::el().w_full().h_full(), Some(modal), 0.0))
        })
    }
    let last_label = crate::catalogue::LANGUAGE_NAMES
        .last()
        .expect("languages")
        .1;
    let mut rt = rune::Runtime::new(
        LangState {
            open: true,
            selected: crate::catalogue::LANGUAGE_NAMES[0].1,
        },
        view,
        (844.0, 390.0),
        rune::Env::new(true, 1.0),
    );
    scroll_landscape_picker_and_pick_last(&mut rt, "locale-popover", last_label);
    assert_eq!(rt.state.selected, last_label);
    assert!(!rt.state.open);
}

#[test]
fn safe_area_palette_picker_scrolls_and_selects_last_option_in_landscape() {
    #[derive(Default)]
    struct PaletteState {
        open: bool,
        selected: String,
    }
    const PRESETS: [&str; 14] = [
        "Graphite",
        "Porcelain",
        "Carbon",
        "Nord",
        "Dracula",
        "Monokai",
        "Solarized",
        "Gruvbox",
        "Catppuccin",
        "Tokyo",
        "Kanagawa",
        "RosePine",
        "Everforest",
        "Vesper",
    ];
    fn view(s: &PaletteState, cx: &mut rune::Cx<PaletteState>) -> El {
        render(cx, |cx| {
            let mut layers = Vec::new();
            let control = crate::settings::palette_picker("palette", "Palette", &PRESETS)
                .current(Some(s.selected.as_str()))
                .open(s.open)
                .anchor_bounds(Some("embedded-preferences"))
                .on_toggle(|s: &mut PaletteState| s.open = !s.open)
                .on_close(|s: &mut PaletteState| s.open = false)
                .on_choose(|s: &mut PaletteState, chosen, _| {
                    s.selected = chosen.to_owned();
                    s.open = false;
                });
            let picker = crate::settings::build_picker(control, &mut layers);
            let modal = crate::settings::embedded_narrow_frame(
                "Settings",
                crate::settings::narrow_pane("general", rune::el(), [picker]),
                layers,
                |s: &mut PaletteState, _| s.open = false,
            );
            safe_area(cx, web_root(rune::el().w_full().h_full(), Some(modal), 0.0))
        })
    }
    let mut rt = rune::Runtime::new(
        PaletteState {
            open: true,
            selected: PRESETS[0].to_owned(),
        },
        view,
        (844.0, 390.0),
        rune::Env::new(true, 1.0),
    );
    scroll_landscape_picker_and_pick_last(&mut rt, "palette-content", "Vesper");
    assert_eq!(rt.state.selected, "Vesper");
    assert!(!rt.state.open);
}

#[test]
fn shared_button_responds_once_to_enter_and_space_when_enabled() {
    fn view(&(disabled, _): &(bool, usize), _: &mut rune::Cx<(bool, usize)>) -> El {
        button("Save", disabled, |s: &mut (bool, usize)| s.1 += 1).key("save")
    }
    for disabled in [false, true] {
        let mut rt = rune::Runtime::new(
            (disabled, 0),
            view,
            (320.0, 180.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus("save", true));
        rt.frame(0.01);
        for (index, key) in [rune::Key::Enter, rune::Key::Text(" ".into())]
            .into_iter()
            .enumerate()
        {
            let key = rune::KeyEvent {
                key,
                mods: rune::Mods::default(),
            };
            rt.key(key.clone());
            rt.repeat_key(key.clone());
            rt.key_up(key);
            rt.frame(0.02 + index as f64 * 0.01);
            assert_eq!(rt.state.1, if disabled { 0 } else { index + 1 });
        }
    }
}

#[test]
fn render_appearance_is_scoped_and_tracks_rune() {
    assert!(!dark());
    with_appearance(true, || {
        assert!(dark());
        with_appearance(false, || assert!(!dark()));
        assert!(dark());
    });
    assert!(!dark());
}

#[test]
fn localized_dialog_and_combobox_forward_accessible_labels() {
    fn has_node(node: &rune::rune_json::Value, role: &str, name: &str) -> bool {
        if node["role"].as_str() == Some(role) && node["name"].as_str() == Some(name) {
            return true;
        }
        node["children"]
            .as_array()
            .is_some_and(|children| children.iter().any(|child| has_node(child, role, name)))
    }

    fn dialog_view(open: &bool, cx: &mut rune::Cx<bool>) -> El {
        render(cx, |_| {
            let mut layers = Vec::new();
            dialog("confirm", "Confirmer", "Fermer", |open: &mut bool| {
                *open = false
            })
            .open(*open)
            .build(&kit(dark()), &mut layers);
            rune::el().w_full().h_full().children(layers)
        })
    }
    let mut dialog_rt = rune::Runtime::new(
        true,
        dialog_view,
        (480.0, 320.0),
        rune::Env::new(false, 1.0),
    );
    dialog_rt.frame(0.0);
    let tree = dialog_rt.accessibility_json();
    assert!(has_node(&tree, "button", "Fermer"), "{tree}");
    assert!(!has_node(&tree, "button", "Close"), "{tree}");

    fn combo_view(
        state: &rune_kit::ComboboxState,
        cx: &mut rune::Cx<rune_kit::ComboboxState>,
    ) -> El {
        render(cx, |_| {
            let mut layers = Vec::new();
            let options = [
                rune_kit::ComboboxOption::new("a", "Alpha"),
                rune_kit::ComboboxOption::new("b", "Beta"),
            ];
            let trigger = combobox(
                "models",
                "Modèle",
                "Rechercher des modèles",
                state,
                &options,
                |s: &mut rune_kit::ComboboxState| s,
            )
            .build_in(&mut layers);
            rune::col()
                .w_full()
                .h_full()
                .child(trigger)
                .children(layers)
        })
    }
    let mut combo_rt = rune::Runtime::new(
        rune_kit::ComboboxState::default(),
        combo_view,
        (480.0, 320.0),
        rune::Env::new(false, 1.0),
    );
    combo_rt.frame(0.0);
    let (x, y) = combo_rt.find("models-trigger").unwrap();
    combo_rt.pointer_down(x, y);
    combo_rt.pointer_up(x, y);
    combo_rt.frame(0.02);
    let tree = combo_rt.accessibility_json();
    assert!(
        has_node(&tree, "editable-combo-box", "Rechercher des modèles"),
        "{tree}"
    );
}

#[test]
fn touch_mode_suppresses_focus_tooltips_after_escape_dismissal() {
    fn view(open: &bool, cx: &mut rune::Cx<bool>) -> El {
        render(cx, |_| {
            let trigger = rune::el()
                .key("trigger")
                .role("button")
                .label("More actions")
                .help("More actions")
                .focusable(true)
                .size(40.0, 40.0)
                .on_press(|open: &mut bool| *open = !*open);
            let mut layers = Vec::new();
            if *open {
                layers.push(
                    rune::col()
                        .key("menu")
                        .role("menu")
                        .focusable(true)
                        .autofocus()
                        .focus_return("trigger")
                        .size(120.0, 40.0)
                        .modal(true, |open: &mut bool| *open = false),
                );
            }
            with_overlays(rune::col().w_full().h_full().child(trigger), layers)
        })
    }

    let mut touch_rt = rune::Runtime::new(false, view, (320.0, 240.0), rune::Env::new(true, 1.0));
    touch_rt.set_touch_controls(true);
    touch_rt.frame(0.0);
    let (x, y) = touch_rt.find("trigger").expect("trigger");
    touch_rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    touch_rt.touch(1, rune::TouchPhase::Ended, x, y, 0.02);
    touch_rt.frame(0.02);
    assert!(
        touch_rt.touch_controls(),
        "touch tap must stay in touch mode"
    );
    assert!(touch_rt.state, "tapping trigger must open menu");
    let esc = rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    };
    touch_rt.key(esc.clone());
    touch_rt.key_up(esc);
    touch_rt.frame(0.02);
    touch_rt.frame(0.6);
    assert!(!touch_rt.state, "Escape must dismiss menu");
    assert!(
        touch_rt.help_tooltip().is_none(),
        "touch Escape dismissal must not leave a focus tooltip behind"
    );

    let mut desktop_rt = rune::Runtime::new(false, view, (320.0, 240.0), rune::Env::new(true, 1.0));
    desktop_rt.frame(0.0);
    let tab = rune::KeyEvent {
        key: rune::Key::Tab,
        mods: rune::Mods::default(),
    };
    desktop_rt.key(tab.clone());
    desktop_rt.key_up(tab);
    desktop_rt.frame(0.02);
    assert_eq!(
        desktop_rt.help_tooltip().map(|(text, _)| text),
        Some("More actions".into()),
        "desktop keyboard focus must retain focus tooltips"
    );
}
