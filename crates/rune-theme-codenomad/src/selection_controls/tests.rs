use super::*;
use rune::{Env, Key, KeyEvent, Mods, Runtime, col};
use serde_json::Value;

fn find_a11y<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|c| find_a11y(c, key))
}

fn has_state(node: &Value, state: &str) -> bool {
    node["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|s| s == state))
}

fn send_key<S: 'static>(rt: &mut Runtime<S>, key: Key) {
    let ev = KeyEvent {
        key,
        mods: Mods::default(),
    };
    rt.key(ev.clone());
    rt.key_up(ev);
    rt.frame(1.0 / 60.0);
}

#[test]
fn switch_enforces_capsule_geometry_tones_touch_target_and_space_enter() {
    #[derive(Default)]
    struct App {
        regular: bool,
        compact_green: bool,
        disabled_hits: usize,
    }

    let mut rt = Runtime::new(
        App {
            regular: true,
            compact_green: true,
            disabled_hits: 0,
        },
        |s, cx| {
            layout::render_with_dark(cx, true, |_| {
                col()
                    .w_full()
                    .h_full()
                    .child(
                        Switch::new("Auto save", s.regular)
                            .on_toggle(|s: &mut App| s.regular = !s.regular)
                            .build()
                            .key("sw-regular"),
                    )
                    .child(
                        Switch::new("Plugin — Global", s.compact_green)
                            .compact()
                            .tone(SwitchTone::Success)
                            .on_toggle(|s: &mut App| s.compact_green = !s.compact_green)
                            .build()
                            .key("sw-green"),
                    )
                    .child(
                        Switch::new("Locked", true)
                            .compact()
                            .disabled(true)
                            .on_toggle(|s: &mut App| s.disabled_hits += 1)
                            .build()
                            .key("sw-disabled"),
                    )
            })
        },
        (320.0, 200.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let reg = find_a11y(&tree, "sw-regular").expect("sw-regular");
    assert_eq!(reg["role"], "switch");
    assert!(has_state(reg, "checked"));
    let dis = find_a11y(&tree, "sw-disabled").expect("sw-disabled");
    assert_eq!(dis["role"], "switch");
    assert!(has_state(dis, "disabled"));

    // Rounded capsule track & circular thumb on both tones, with distinct accent vs green fills.
    let els = rt.elements();
    let track = |key: &str| {
        let root = els
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .expect("switch");
        let prefix = format!("{}/", root.path);
        els.iter()
            .find(|e| e.path.starts_with(&prefix) && e.key.as_deref() == Some("control"))
            .expect("track")
    };
    let reg_track = track("sw-regular");
    let green_track = track("sw-green");
    assert!((reg_track.radius - reg_track.rect[3] * 0.5).abs() < 0.1);
    assert!((green_track.radius - green_track.rect[3] * 0.5).abs() < 0.1);
    assert!(reg_track.fill.b > reg_track.fill.g);
    assert!(green_track.fill.g > green_track.fill.r && green_track.fill.g > green_track.fill.b);

    // Space and Enter toggle focused switch; disabled switch stays inert.
    rt.update(|_, tx| tx.focus("sw-regular", true));
    rt.frame(0.0);
    send_key(&mut rt, Key::Text(" ".into()));
    assert!(!rt.state.regular, "Space must toggle switch");
    send_key(&mut rt, Key::Enter);
    assert!(rt.state.regular, "Enter must toggle switch");

    let (dx, dy) = rt.find("sw-disabled").expect("sw-disabled");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.disabled_hits, 0);

    // Touch mode expands switch hit area to TouchTarget.
    rt.set_touch_controls(true);
    rt.frame(0.0);
    let min_touch = tokens(true).length(Length::TouchTarget).px();
    let touch_el = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("sw-green"))
        .expect("sw-green");
    assert!(touch_el.rect[2] >= min_touch - 0.5 && touch_el.rect[3] >= min_touch - 0.5);
}

#[test]
fn checkbox_enforces_square_geometry_space_enter_disabled_and_locked() {
    #[derive(Default)]
    struct App {
        checked: bool,
        disabled_hits: usize,
        locked_hits: usize,
    }

    let mut rt = Runtime::new(
        App {
            checked: true,
            disabled_hits: 0,
            locked_hits: 0,
        },
        |s, _| {
            layout::with_appearance(true, || {
                col()
                    .w_full()
                    .h_full()
                    .child(
                        Checkbox::new("Remember choice", s.checked)
                            .on_toggle(|s: &mut App| s.checked = !s.checked)
                            .build()
                            .key("cb-main"),
                    )
                    .child(
                        Checkbox::cell("Cell", false)
                            .indeterminate(true)
                            .build()
                            .key("cb-mixed"),
                    )
                    .child(
                        Checkbox::compact("Disabled", false)
                            .disabled(true)
                            .on_toggle(|s: &mut App| s.disabled_hits += 1)
                            .build()
                            .key("cb-disabled"),
                    )
                    .child(
                        Checkbox::compact("Locked", true)
                            .locked(true)
                            .on_toggle(|s: &mut App| s.locked_hits += 1)
                            .build()
                            .key("cb-locked"),
                    )
            })
        },
        (320.0, 220.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let els = rt.elements();
    let root = els
        .iter()
        .find(|e| e.key.as_deref() == Some("cb-main"))
        .expect("cb-main");
    let ind = els
        .iter()
        .find(|e| e.path.starts_with(&root.path) && e.key.as_deref() == Some("indicator"))
        .expect("checkbox indicator");
    assert_eq!(ind.radius, 0.0, "checkbox indicator must stay square");
    assert_eq!(ind.fill, tokens(true).color("accent-primary"));

    let tree = rt.accessibility_json();
    let main = find_a11y(&tree, "cb-main").expect("cb-main");
    assert_eq!(main["role"], "check-box");
    assert!(has_state(main, "checked"));
    let mixed = find_a11y(&tree, "cb-mixed").expect("cb-mixed");
    assert!(has_state(mixed, "mixed"));
    let dis = find_a11y(&tree, "cb-disabled").expect("cb-disabled");
    assert!(has_state(dis, "disabled"));
    let locked = find_a11y(&tree, "cb-locked").expect("cb-locked");
    assert!(has_state(locked, "disabled"));

    // Space and Enter toggle enabled checkbox.
    rt.update(|_, tx| tx.focus("cb-main", true));
    rt.frame(0.0);
    send_key(&mut rt, Key::Text(" ".into()));
    assert!(!rt.state.checked, "Space must toggle checkbox");
    send_key(&mut rt, Key::Enter);
    assert!(rt.state.checked, "Enter must toggle checkbox");

    // Locked checkbox stays focusable yet ignores Space, Enter, and click.
    rt.update(|_, tx| tx.focus("cb-locked", true));
    rt.frame(0.0);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.focused && e.key.as_deref() == Some("cb-locked")),
        "locked checkbox must remain focusable"
    );
    send_key(&mut rt, Key::Text(" ".into()));
    send_key(&mut rt, Key::Enter);
    let (lx, ly) = rt.find("cb-locked").expect("cb-locked");
    rt.pointer_down(lx, ly);
    rt.pointer_up(lx, ly);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.locked_hits, 0);

    // Disabled checkbox ignores click.
    let (dx, dy) = rt.find("cb-disabled").expect("cb-disabled");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.disabled_hits, 0);
}

#[test]
fn radio_group_enforces_round_indicator_and_roving_keyboard_selection() {
    #[derive(Default)]
    struct App {
        selected: usize,
    }

    let mut rt = Runtime::new(
        App::default(),
        |s, _| {
            layout::with_appearance(true, || {
                RadioGroup::new("scope-group", "Scope")
                    .horizontal()
                    .item(Radio::new("global", "Global", s.selected == 0).key("radio-global"))
                    .item(
                        Radio::new("locked", "Locked", s.selected == 1)
                            .disabled(true)
                            .key("radio-locked"),
                    )
                    .item(Radio::new("project", "Project", s.selected == 2).key("radio-project"))
                    .on_select(|s: &mut App, index, _| s.selected = index)
                    .build()
            })
        },
        (360.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let els = rt.elements();
    let root = els
        .iter()
        .find(|e| e.key.as_deref() == Some("radio-global"))
        .expect("radio-global");
    let ind = els
        .iter()
        .find(|e| e.path.starts_with(&root.path) && e.key.as_deref() == Some("indicator"))
        .expect("radio indicator");
    let mark = els
        .iter()
        .find(|e| e.path.starts_with(&root.path) && e.key.as_deref() == Some("mark"))
        .expect("radio mark");
    assert_eq!(ind.radius, INDICATOR_SIZE * 0.5);
    assert_eq!(mark.radius, INDICATOR_SIZE * 0.25);

    let tree = rt.accessibility_json();
    let group = find_a11y(&tree, "scope-group").expect("scope-group");
    assert_eq!(group["role"], "radio-group");
    let r0 = find_a11y(&tree, "radio-global").expect("radio-global");
    assert_eq!(r0["role"], "radio-button");
    assert!(has_state(r0, "checked"));
    assert_eq!(r0["position"], 1);

    // ArrowRight skips disabled radio-locked and selects radio-project.
    rt.update(|_, tx| tx.focus("radio-global", true));
    rt.frame(0.0);
    send_key(&mut rt, Key::Right);
    assert_eq!(rt.state.selected, 2);
    send_key(&mut rt, Key::Home);
    assert_eq!(rt.state.selected, 0);
}

#[test]
fn selection_controls_use_white_mark_on_saturated_fills_and_black_on_pale_pastels() {
    let find_palette = |id: &str| {
        crate::palettes::built_in()
            .iter()
            .find(|p| p.id == id)
            .unwrap_or_else(|| panic!("built-in palette {id}"))
    };

    let render_marks =
        |palette: &'static crate::palettes::Palette| -> (Color, Color, Color, Color) {
            let mut rt = Runtime::new(
                palette,
                |&palette, cx| {
                    crate::palettes::with_palette(Some(palette), || {
                        layout::render_with_dark(cx, palette.dark, |_| {
                            col()
                                .w_full()
                                .h_full()
                                .child(
                                    Switch::new("Accent", true)
                                        .tone(SwitchTone::Accent)
                                        .build()
                                        .key("sw-accent"),
                                )
                                .child(
                                    Switch::new("Success", true)
                                        .tone(SwitchTone::Success)
                                        .build()
                                        .key("sw-success"),
                                )
                                .child(Radio::new("r", "Radio", true).key("radio-on").build())
                                .child(Checkbox::new("Check", true).build().key("cb-on"))
                        })
                    })
                },
                (240.0, 200.0),
                Env::new(palette.dark, 1.0),
            );
            rt.frame(0.0);
            let els = rt.elements();
            let child_el = |parent_key: &str, child_key: &str| {
                let root = els
                    .iter()
                    .find(|e| e.key.as_deref() == Some(parent_key))
                    .expect(parent_key);
                let prefix = format!("{}/", root.path);
                els.iter()
                    .find(|e| e.path.starts_with(&prefix) && e.key.as_deref() == Some(child_key))
                    .expect(child_key)
            };
            (
                child_el("sw-accent", "thumb").fill,
                child_el("sw-success", "thumb").fill,
                child_el("radio-on", "mark").fill,
                child_el("cb-on", "mark")
                    .text_color
                    .expect("checkbox mark icon color"),
            )
        };

    // Classic dark uses saturated blue (#4D7AFE) and green (#4CAF50): all thumbs/marks stay white.
    let (acc, suc, radio, check) = render_marks(find_palette("classic"));
    assert_eq!(acc, Color::WHITE);
    assert_eq!(suc, Color::WHITE);
    assert_eq!(radio, Color::WHITE);
    assert_eq!(check, Color::WHITE);

    // Classic dark high-contrast keeps white on #558FFF accent and switches to black on bright #54D459 green.
    let classic_hc = crate::palettes::increased_contrast(Some(find_palette("classic")), true)
        .expect("classic high-contrast palette");
    let (acc, suc, radio, check) = render_marks(classic_hc);
    assert_eq!(acc, Color::WHITE);
    assert_eq!(suc, Color::BLACK);
    assert_eq!(radio, Color::WHITE);
    assert_eq!(check, Color::WHITE);

    // Mist dark uses pale lime (#D0ED9C) and mint (#81C1A8): dark marks preserve contrast.
    let (acc, suc, radio, check) = render_marks(find_palette("mist"));
    assert_eq!(acc, Color::BLACK);
    assert_eq!(suc, Color::BLACK);
    assert_eq!(radio, Color::BLACK);
    assert_eq!(check, Color::BLACK);

    // Parchment light pairs a pale olive accent (#A9BA45) with a dark forest success (#496C42).
    let (acc, suc, radio, check) = render_marks(find_palette("parchment"));
    assert_eq!(acc, Color::BLACK);
    assert_eq!(suc, Color::WHITE);
    assert_eq!(radio, Color::BLACK);
    assert_eq!(check, Color::BLACK);
}
