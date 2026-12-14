use super::*;
use crate::palettes;
use rune::{Cx, Env, Key, KeyEvent, Mods, Runtime, render::KIND_RECT};
use serde_json::Value;

fn full_editor(start: usize, end: usize) -> Runtime<rune::TextEdit> {
    let mut edit = rune::TextEdit::default();
    edit.paste("abcd");
    edit.focused = true;
    edit.set_selection(start, end);
    let mut rt = Runtime::new(
        edit,
        |edit, cx| {
            layout::render(cx, |_| {
                bounded_textarea::<rune::TextEdit>("reason", edit, "Reason", "", false, 4, |s| s)
            })
        },
        (240.0, 80.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt
}

#[test]
fn ime_commit_at_cap_preserves_suffix_and_undo_history() {
    let mut rt = full_editor(1, 1);
    rt.ime(rune::Ime::Commit("XY".into()));
    rt.frame(0.0);
    assert_eq!(rt.state.text, "abcd");
    assert_eq!(rt.state.range(), (1, 1));

    rt.state.set_selection(1, 2);
    rt.ime(rune::Ime::Commit("XY".into()));
    rt.frame(0.0);
    assert_eq!(rt.state.text, "aXcd");
    rt.state.undo();
    assert_eq!(rt.state.text, "abcd");
    rt.state.undo();
    assert_eq!(rt.state.text, "");
}

#[test]
fn astral_paste_without_room_preserves_selection() {
    let mut rt = full_editor(1, 2);
    rt.paste("😀");
    rt.frame(0.0);
    assert_eq!(rt.state.text, "abcd");
    assert_eq!(rt.state.range(), (1, 2));
    assert_eq!(rt.state.history_len(), (1, 0));
}

#[test]
fn compact_paste_flattens_line_breaks_within_utf16_budget_and_keeps_suffix() {
    let expected = "A B C D😀z";
    let prefix = "x".repeat(MAX_FORM_EDITOR_UTF16 - expected.encode_utf16().count());
    let mut edit = rune::TextEdit::new(format!("{prefix}z"));
    edit.focused = true;
    edit.set_caret(prefix.len());
    let mut rt = Runtime::new(
        edit,
        |edit, cx| {
            layout::render(cx, |_| {
                form_text_input::<rune::TextEdit>(
                    "other",
                    edit,
                    "Other",
                    "",
                    None,
                    false,
                    false,
                    false,
                    |s| s,
                )
            })
        },
        (240.0, 80.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt.paste("A\r\nB\nC\rD😀!");
    rt.frame(0.0);
    assert_eq!(rt.state.text.strip_prefix(&prefix), Some(expected));
}

#[test]
fn astral_key_without_room_preserves_selection() {
    let mut rt = full_editor(1, 2);
    rt.key(KeyEvent::from(Key::Text("😀".into())));
    rt.frame(0.0);
    assert_eq!(rt.state.text, "abcd");
    assert_eq!(rt.state.range(), (1, 2));
    assert_eq!(rt.state.history_len(), (1, 0));
}

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn has_state(node: &Value, state: &str) -> bool {
    node["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|s| s == state))
}

#[derive(Default)]
struct Demo {
    radio: usize,
    checked_a: bool,
    checked_b: bool,
    custom: rune::TextEdit,
    locked: bool,
}

fn demo_view(s: &Demo, cx: &mut Cx<Demo>) -> El {
    layout::render(cx, |_| {
        col()
            .w_full()
            .h_full()
            .child(form_header("Question", "Confirm deployment", false))
            .child(form_error("Unsupported form"))
            .child(field_heading("Environment", true).key("field-heading"))
            .child(field_description("Choose a target").key("field-description"))
            .child(radio_group(
                "radio-grp",
                "Choice",
                None,
                false,
                true,
                false,
                vec![
                    radio_option(
                        "opt-a",
                        "Alpha",
                        Some("First choice"),
                        None,
                        s.radio == 0,
                        s.locked,
                        true,
                        (1, 2),
                        |s: &mut Demo| s.radio = 0,
                    ),
                    radio_option(
                        "opt-b",
                        "https://example.invalid/very/long/unbroken/option/segment/that/must/wrap/anywhere",
                        Some("unbroken_description_token_without_spaces_for_mobile_wrap_check_1234567890"),
                        None,
                        s.radio == 1,
                        s.locked,
                        true,
                        (2, 2),
                        |s: &mut Demo| s.radio = 1,
                    ),
                ],
            ))
            .child(clear_choice_button(
                "clear-btn",
                "Clear",
                "Choice · Clear",
                s.locked,
                |s: &mut Demo, _| s.radio = 0,
            ))
            .child(form_textarea(
                "custom-input",
                &s.custom,
                "Other values",
                None,
                s.locked,
                true,
                false,
                |s: &mut Demo| &mut s.custom,
            ))
            .child(checkbox_group(
                "check-grp",
                "Tags",
                Some("Question Required"),
                vec![
                    checkbox_option(
                        "chk-a",
                        "Enable logging",
                        Some("Detailed output"),
                        Some("Question Required"),
                        s.checked_a,
                        s.locked,
                        false,
                        |s: &mut Demo| s.checked_a = !s.checked_a,
                    ),
                    checkbox_option(
                        "chk-b",
                        "Dry run",
                        None,
                        Some("Question Required"),
                        s.checked_b,
                        s.locked,
                        false,
                        |s: &mut Demo| s.checked_b = !s.checked_b,
                    ),
                ],
            ))
            .child(primary_button(
                "submit-btn",
                "Submit",
                s.locked,
                |_: &mut Demo| {},
            ))
    })
}

fn assert_palette_controls(label: &str, dark: bool) {
    let demo = Demo {
        radio: 0,
        checked_a: false,
        checked_b: true,
        custom: rune::TextEdit::new("Custom answer"),
        locked: false,
    };
    let mut rt = Runtime::new(demo, demo_view, (240.0, 720.0), Env::new(dark, 1.0));
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    let group = node(&tree, "radio-grp").unwrap();
    assert_eq!(group["role"], "radio-group");
    assert_eq!(group["name"], "Choice");
    assert!(has_state(group, "required"), "{group}");

    let check_group = node(&tree, "check-grp").unwrap();
    assert_eq!(check_group["role"], "group");
    assert!(!has_state(check_group, "required"), "{check_group}");
    assert_eq!(check_group["description"], "Question Required");

    let opt_a = node(&tree, "opt-a").unwrap();
    assert_eq!(opt_a["role"], "radio-button");
    assert_eq!(opt_a["name"], "Alpha");
    assert_eq!(opt_a["description"], "First choice");
    assert_eq!(opt_a["position"], 1);
    assert!(has_state(opt_a, "checked"), "{opt_a}");

    let opt_b = node(&tree, "opt-b").unwrap();
    assert_eq!(opt_b["role"], "radio-button");
    assert_eq!(opt_b["position"], 2);
    assert!(has_state(opt_b, "unchecked"), "{opt_b}");

    let chk_a = node(&tree, "chk-a").unwrap();
    assert_eq!(chk_a["role"], "check-box");
    assert_eq!(chk_a["name"], "Enable logging");
    assert_eq!(chk_a["description"], "Detailed output · Question Required");
    assert!(has_state(chk_a, "unchecked"), "{chk_a}");

    let chk_b = node(&tree, "chk-b").unwrap();
    assert_eq!(chk_b["role"], "check-box");
    assert_eq!(chk_b["name"], "Dry run");
    assert_eq!(chk_b["description"], "Question Required");
    assert!(has_state(chk_b, "checked"), "{chk_b}");

    let els = rt.elements();
    for key in ["opt-a", "opt-b", "clear-btn", "chk-a", "chk-b"] {
        let root = els.iter().find(|e| e.key.as_deref() == Some(key)).unwrap();
        assert_eq!(root.radius, 0.0, "{label}/{key} must stay square");
        let is_radio = matches!(key, "opt-a" | "opt-b");
        for child in els.iter().filter(|e| e.path.starts_with(&root.path)) {
            let expected = if is_radio && child.key.as_deref() == Some("indicator") {
                8.0
            } else if is_radio && child.key.as_deref() == Some("mark") {
                4.0
            } else {
                0.0
            };
            assert_eq!(
                child.radius, expected,
                "{label}/{key} child {} unexpected radius",
                child.path
            );
        }
    }

    let t = tokens(dark);
    for (key, expected) in [
        ("form-eyebrow", t.color("text-secondary")),
        ("form-title", t.color("text-primary")),
        ("form-unsupported", t.color("status-error")),
        ("heading-text", t.color("text-secondary")),
        ("required-marker", t.color("status-error")),
        ("field-description", t.color("text-secondary")),
    ] {
        let text_el = els
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("{label}: missing form copy {key}"));
        assert_eq!(
            text_el.text_color,
            Some(expected),
            "{label}/{key} must use its palette token"
        );
    }

    let clear = els
        .iter()
        .find(|e| e.key.as_deref() == Some("clear-btn"))
        .unwrap();
    assert_eq!(clear.fill, t.color("surface-control"));
    assert_eq!(clear.border_color, Some(t.color("border-base")));
    let clear_label = els
        .iter()
        .find(|e| e.key.as_deref() == Some("label") && e.path.starts_with(&clear.path))
        .unwrap();
    assert_eq!(clear_label.text_color, Some(t.color("text-primary")));

    let box_el = els
        .iter()
        .find(|e| e.key.as_deref() == Some("custom-input"))
        .expect("custom-input box");
    assert_eq!(box_el.radius, 0.0, "{label}/custom-input must stay square");
    assert_eq!(box_el.fill, t.color("surface-field"));
    assert_eq!(box_el.border_color, Some(t.color("border-base")));
    let input_el = els
        .iter()
        .find(|e| e.key.as_deref() == Some("input") && e.path.starts_with(&box_el.path))
        .expect("custom-input inner input");
    assert_eq!(input_el.text_color, Some(t.color("text-primary")));

    let submit_el = els
        .iter()
        .find(|e| e.key.as_deref() == Some("submit-btn"))
        .expect("submit-btn element");
    assert_eq!(submit_el.fill, t.color("accent-primary"));
    let submit_label = els
        .iter()
        .find(|e| e.key.as_deref() == Some("label") && e.path.starts_with(&submit_el.path))
        .expect("submit-btn label element");
    assert_eq!(submit_label.text_color, Some(t.color("text-on-accent")));

    for key in ["opt-a", "chk-b"] {
        let card = els.iter().find(|e| e.key.as_deref() == Some(key)).unwrap();
        assert_eq!(card.fill, t.color("menu-item-selected-bg"));
        assert_eq!(card.border_color, Some(t.color("accent-primary")));
        let indicator = els
            .iter()
            .find(|e| e.key.as_deref() == Some("indicator") && e.path.starts_with(&card.path))
            .unwrap();
        assert_eq!(indicator.fill, t.color("accent-primary"));
        assert_eq!(indicator.border_color, Some(t.color("accent-primary")));
        let mark = els
            .iter()
            .find(|e| e.key.as_deref() == Some("mark") && e.path.starts_with(&card.path))
            .unwrap();
        if key == "opt-a" {
            assert_eq!(mark.fill, t.color("text-on-accent"));
        } else {
            assert_eq!(mark.text_color, Some(t.color("text-on-accent")));
        }
    }

    for key in ["opt-b", "chk-a"] {
        let card = els.iter().find(|e| e.key.as_deref() == Some(key)).unwrap();
        assert_eq!(card.fill, t.color("surface-control"));
        assert_eq!(card.border_color, Some(t.color("border-base")));
    }

    // Overlong unbroken option label and description wrap within 240px width.
    let opt_b_card = els
        .iter()
        .find(|e| e.key.as_deref() == Some("opt-b"))
        .unwrap();
    let opt_b_label = els
        .iter()
        .find(|e| e.key.as_deref() == Some("label") && e.path.starts_with(&opt_b_card.path))
        .unwrap();
    let opt_b_desc = els
        .iter()
        .find(|e| e.key.as_deref() == Some("description") && e.path.starts_with(&opt_b_card.path))
        .unwrap();
    assert!(
        opt_b_label.rect[0] + opt_b_label.rect[2] <= opt_b_card.rect[0] + opt_b_card.rect[2] + 0.5,
        "{label}: unbroken label overflowed card: label={:?} card={:?}",
        opt_b_label.rect,
        opt_b_card.rect
    );
    assert!(
        opt_b_desc.rect[0] + opt_b_desc.rect[2] <= opt_b_card.rect[0] + opt_b_card.rect[2] + 0.5,
        "{label}: unbroken description overflowed card: desc={:?} card={:?}",
        opt_b_desc.rect,
        opt_b_card.rect
    );
    assert!(
        opt_b_label.rect[3] > t.text(TextRole::Button).line_px() * 1.5,
        "{label}: unbroken label should wrap across multiple lines: {:?}",
        opt_b_label.rect
    );
    assert!(
        opt_b_desc.rect[3] > t.text(TextRole::Small).line_px() * 1.5,
        "{label}: unbroken description should wrap across multiple lines: {:?}",
        opt_b_desc.rect
    );

    // Tabbing into an already-selected radio, Clear button, or unchecked checkbox paints a square
    // 2px focus ring inset inside its 1px border; programmatic keyboard focus on form-header paints
    // a square 2px focus ring around the header.
    let assert_ring = |rt: &Runtime<Demo>, key: &str, inset: f32| {
        let focused_el = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap();
        assert!(
            focused_el.focused && focused_el.focus_visible,
            "{label}/{key}: control must show visible keyboard focus"
        );
        let expected_ring = [
            focused_el.rect[0] + inset,
            focused_el.rect[1] + inset,
            focused_el.rect[2] - inset * 2.0,
            focused_el.rect[3] - inset * 2.0,
        ];
        let ring = rt.instances.iter().find(|inst| {
            inst.params[1] == KIND_RECT
                && (inst.params[0] - 2.0).abs() < 0.01
                && inst.border[3] > 0.0
                && inst.radii == [0.0; 4]
                && (0..4).all(|i| (inst.rect[i] - expected_ring[i]).abs() <= 1.0)
        });
        assert!(
            ring.is_some(),
            "{label}/{key}: missing expected square 2px focus ring: el={:?} expected_ring={:?}",
            focused_el.rect,
            expected_ring
        );
    };

    let mut now = 0.0;
    rt.update(|_, tx| tx.focus(FORM_FOCUS_ANCHOR, true));
    now += 1.0;
    rt.frame(now);
    assert_ring(&rt, FORM_FOCUS_ANCHOR, 0.0);

    let tab = KeyEvent {
        key: Key::Tab,
        mods: Mods::default(),
    };
    rt.key(tab.clone());
    rt.key_up(tab.clone());
    now += 1.0;
    rt.frame(now);
    assert_ring(&rt, "opt-a", 2.0);

    rt.key(tab.clone());
    rt.key_up(tab.clone());
    now += 1.0;
    rt.frame(now);
    assert_ring(&rt, "clear-btn", 2.0);

    rt.key(tab.clone());
    rt.key_up(tab.clone());
    now += 1.0;
    rt.frame(now);
    rt.key(tab.clone());
    rt.key_up(tab);
    now += 1.0;
    rt.frame(now);
    assert_ring(&rt, "chk-a", 2.0);

    let locked_demo = Demo {
        radio: 0,
        checked_a: false,
        checked_b: true,
        custom: rune::TextEdit::new("Locked answer"),
        locked: true,
    };
    let mut lrt = Runtime::new(locked_demo, demo_view, (240.0, 720.0), Env::new(dark, 1.0));
    lrt.frame(0.0);
    let ltree = lrt.accessibility_json();
    for disabled_key in ["opt-a", "opt-b", "clear-btn", "chk-a", "chk-b"] {
        assert!(
            has_state(node(&ltree, disabled_key).unwrap(), "disabled"),
            "{label}: locked {disabled_key} must expose disabled state"
        );
    }
}

#[test]
fn radio_and_checkbox_options_preserve_tokens_focus_and_wrapping_across_all_palettes() {
    for dark in [false, true] {
        palettes::with_palette(None, || {
            assert_palette_controls(
                if dark {
                    "default-dark"
                } else {
                    "default-light"
                },
                dark,
            );
        });
        let hc = palettes::increased_contrast(None, dark).expect("high-contrast default");
        palettes::with_palette(Some(hc), || {
            assert_palette_controls(
                if dark {
                    "default-dark-hc"
                } else {
                    "default-light-hc"
                },
                dark,
            );
        });
    }

    for palette in palettes::built_in() {
        palettes::with_palette(Some(palette), || {
            assert_palette_controls(palette.id, palette.dark);
        });
        if let Some(hc) = palettes::increased_contrast(Some(palette), palette.dark) {
            palettes::with_palette(Some(hc), || {
                assert_palette_controls(&format!("{}-hc", palette.id), palette.dark);
            });
        }
    }
}

#[test]
fn reduced_tab_order_reaches_radios_clear_and_checkboxes_with_full_keyboard_access_off() {
    let demo = Demo {
        radio: 0,
        checked_a: false,
        checked_b: true,
        custom: rune::TextEdit::new(""),
        locked: false,
    };
    let mut rt = Runtime::new(demo, demo_view, (240.0, 720.0), Env::new(true, 1.0));
    rt.frame(0.0);
    rt.set_full_keyboard_access(false);

    let focused = |rt: &mut Runtime<Demo>| -> Option<String> {
        let mut key = None;
        rt.update(|_, tx| key = tx.focused().map(str::to_owned));
        key
    };
    let send = |rt: &mut Runtime<Demo>, key: Key| {
        let ev = KeyEvent {
            key,
            mods: Mods::default(),
        };
        rt.key(ev.clone());
        rt.key_up(ev);
        rt.frame(1.0 / 60.0);
    };

    send(&mut rt, Key::Tab);
    assert_eq!(focused(&mut rt).as_deref(), Some("opt-a"));

    // Arrow key inside radio group still moves focus and selects opt-b.
    send(&mut rt, Key::Down);
    assert_eq!(focused(&mut rt).as_deref(), Some("opt-b"));
    assert_eq!(rt.state.radio, 1);

    // Tab advances through Clear button, custom editor, and both checkboxes with FKA off.
    send(&mut rt, Key::Tab);
    assert_eq!(focused(&mut rt).as_deref(), Some("clear-btn"));
    send(&mut rt, Key::Tab);
    assert_eq!(focused(&mut rt).as_deref(), Some("input"));
    send(&mut rt, Key::Tab);
    assert_eq!(focused(&mut rt).as_deref(), Some("chk-a"));
    send(&mut rt, Key::Enter);
    assert!(rt.state.checked_a, "Enter must toggle focused checkbox");
    send(&mut rt, Key::Tab);
    assert_eq!(focused(&mut rt).as_deref(), Some("chk-b"));

    // Tabbing to radio opt-a then activating opt-b via press moves Rune focus to opt-b so a
    // subsequent Space press keeps opt-b checked instead of reverting to opt-a.
    let mut rt2 = Runtime::new(
        Demo {
            radio: 0,
            checked_a: false,
            checked_b: false,
            custom: rune::TextEdit::new(""),
            locked: false,
        },
        demo_view,
        (240.0, 720.0),
        Env::new(true, 1.0),
    );
    rt2.frame(0.0);
    send(&mut rt2, Key::Tab);
    assert_eq!(focused(&mut rt2).as_deref(), Some("opt-a"));
    let (bx, by) = rt2.find("opt-b").expect("opt-b bounds");
    rt2.pointer_down(bx, by);
    rt2.pointer_up(bx, by);
    rt2.frame(1.0 / 60.0);
    assert_eq!(rt2.state.radio, 1, "activating opt-b must check opt-b");
    assert_eq!(
        focused(&mut rt2).as_deref(),
        Some("opt-b"),
        "activating opt-b must move Rune focus to opt-b"
    );
    send(&mut rt2, Key::Text(" ".into()));
    assert_eq!(
        rt2.state.radio, 1,
        "Space after activating opt-b must keep opt-b checked"
    );
    assert_eq!(focused(&mut rt2).as_deref(), Some("opt-b"));
}
