use super::*;
use rune::rune_json::Value;
use rune::{Cx, Env, Key, KeyEvent, Mods, Runtime};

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

#[test]
fn radio_and_checkbox_options_expose_a11y_states_and_tab_focus() {
    let demo = Demo {
        radio: 0,
        checked_a: false,
        checked_b: true,
        custom: rune::TextEdit::new("Custom answer"),
        locked: false,
    };
    let mut rt = Runtime::new(demo, demo_view, (240.0, 720.0), Env::new(true, 1.0));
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

    let assert_focused = |rt: &Runtime<Demo>, key: &str| {
        let focused_el = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap();
        assert!(
            focused_el.focused && focused_el.focus_visible,
            "{key}: control must show visible keyboard focus"
        );
    };

    let mut now = 0.0;
    rt.update(|_, tx| tx.focus(FORM_FOCUS_ANCHOR, true));
    now += 1.0;
    rt.frame(now);
    assert_focused(&rt, FORM_FOCUS_ANCHOR);

    let tab = KeyEvent {
        key: Key::Tab,
        mods: Mods::default(),
    };
    rt.key(tab.clone());
    rt.key_up(tab.clone());
    now += 1.0;
    rt.frame(now);
    assert_focused(&rt, "opt-a");

    rt.key(tab.clone());
    rt.key_up(tab.clone());
    now += 1.0;
    rt.frame(now);
    assert_focused(&rt, "clear-btn");

    rt.key(tab.clone());
    rt.key_up(tab.clone());
    now += 1.0;
    rt.frame(now);
    rt.key(tab.clone());
    rt.key_up(tab);
    now += 1.0;
    rt.frame(now);
    assert_focused(&rt, "chk-a");

    let locked_demo = Demo {
        radio: 0,
        checked_a: false,
        checked_b: true,
        custom: rune::TextEdit::new("Locked answer"),
        locked: true,
    };
    let mut lrt = Runtime::new(locked_demo, demo_view, (240.0, 720.0), Env::new(true, 1.0));
    lrt.frame(0.0);
    let ltree = lrt.accessibility_json();
    for disabled_key in ["opt-a", "opt-b", "clear-btn", "chk-a", "chk-b"] {
        assert!(
            has_state(node(&ltree, disabled_key).unwrap(), "disabled"),
            "locked {disabled_key} must expose disabled state"
        );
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

#[test]
fn radio_group_and_checkbox_option_forward_invalid_description_and_space_toggle() {
    #[derive(Default)]
    struct InvalidDemo {
        checked: bool,
    }

    let mut rt = Runtime::new(
        InvalidDemo::default(),
        |s, cx| {
            layout::render(cx, |_| {
                col()
                    .w_full()
                    .h_full()
                    .child(radio_group(
                        "inv-radio-grp",
                        "Target",
                        Some("Pick one target"),
                        true,
                        true,
                        true,
                        vec![radio_option(
                            "inv-opt-a",
                            "Staging",
                            None,
                            None,
                            false,
                            false,
                            false,
                            (1, 1),
                            |_: &mut InvalidDemo| {},
                        )],
                    ))
                    .child(checkbox_option(
                        "inv-chk-a",
                        "Accept terms",
                        Some("Required before continuing"),
                        None,
                        s.checked,
                        false,
                        true,
                        |s: &mut InvalidDemo| s.checked = !s.checked,
                    ))
            })
        },
        (280.0, 260.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let grp = node(&tree, "inv-radio-grp").expect("inv-radio-grp");
    assert_eq!(grp["role"], "radio-group");
    assert_eq!(grp["description"], "Pick one target");
    assert!(has_state(grp, "required"));
    assert!(has_state(grp, "invalid"));

    let chk = node(&tree, "inv-chk-a").expect("inv-chk-a");
    assert_eq!(chk["role"], "check-box");
    assert!(has_state(chk, "invalid"));
    assert!(has_state(chk, "unchecked"));

    // Pointer click focuses checkbox_option and toggles it; Space toggles it back.
    let (cx, cy) = rt.find("inv-chk-a").expect("inv-chk-a");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.checked, "click must toggle checkbox_option");
    let mut focused_key = None;
    rt.update(|_, tx| focused_key = tx.focused().map(str::to_owned));
    assert_eq!(focused_key.as_deref(), Some("inv-chk-a"));

    let space = KeyEvent {
        key: Key::Text(" ".into()),
        mods: Mods::default(),
    };
    rt.key(space.clone());
    rt.key_up(space);
    rt.frame(1.0 / 60.0);
    assert!(
        !rt.state.checked,
        "Space must toggle focused checkbox_option"
    );
}

#[test]
fn labeled_field_with_associates_suffix_and_assertive_error_with_inner_editor() {
    #[derive(Default)]
    struct FieldState {
        title: rune::TextEdit,
        notes: rune::TextEdit,
        title_error: Option<String>,
        read_only: bool,
    }

    fn view(s: &FieldState, cx: &mut Cx<FieldState>) -> El {
        layout::render(cx, |_| {
            col()
                .w_full()
                .h_full()
                .child(
                    labeled_field_with(
                        "Title",
                        build_text_input(
                            layout::field(&s.title)
                                .label("Title")
                                .invalid(s.title_error.is_some())
                                .read_only(s.read_only)
                                .on_edit(|s: &mut FieldState| &mut s.title),
                        )
                        .key("title-box"),
                        Some("Up to 60 characters"),
                        s.title_error.as_deref(),
                    )
                    .key("title-field"),
                )
                .child(
                    labeled_field(
                        "Notes",
                        build_textarea(
                            layout::textarea(&s.notes)
                                .rows(3)
                                .label("Notes")
                                .return_inserts_newline(true)
                                .on_edit(|s: &mut FieldState| &mut s.notes),
                        )
                        .key("notes-box"),
                    )
                    .key("notes-field"),
                )
        })
    }

    let mut rt = Runtime::new(
        FieldState::default(),
        view,
        (360.0, 320.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // 1. Valid state: group exposes name and suffix description, no error live region.
    let tree = rt.accessibility_json();
    let grp = node(&tree, "title-field").expect("title-field group");
    assert_eq!(grp["role"], "group");
    assert_eq!(grp["name"], "Title");
    assert_eq!(grp["description"].as_str(), Some("Up to 60 characters"));
    assert!(node(grp, "error").is_none());
    let title_input = node(grp, "input").expect("title inner input");
    assert_eq!(title_input["name"], "Title");
    assert!(title_input["description"].is_null());
    assert!(!has_state(title_input, "invalid"));
    assert!(!has_state(title_input, "read-only"));

    // 2. Error appears: assertive live region replaces suffix and attaches to inner editor.
    rt.update(|s, _| s.title_error = Some("Title is required".into()));
    rt.frame(1.0 / 60.0);
    let tree = rt.accessibility_json();
    let grp = node(&tree, "title-field").expect("title-field group");
    assert!(grp["description"].is_null());
    let err = node(grp, "error").expect("assertive error live region");
    assert_eq!(err["name"], "Title is required");
    assert!(has_state(err, "live-assertive"));
    let title_input = node(grp, "input").expect("title inner input");
    assert_eq!(
        title_input["description"].as_str(),
        Some("Title is required")
    );
    assert!(has_state(title_input, "invalid"));

    // 3. Clearing error restores suffix and removes error from editor description.
    rt.update(|s, _| s.title_error = None);
    rt.frame(2.0 / 60.0);
    let tree = rt.accessibility_json();
    let grp = node(&tree, "title-field").expect("title-field group");
    assert_eq!(grp["description"].as_str(), Some("Up to 60 characters"));
    assert!(node(grp, "error").is_none());
    let title_input = node(grp, "input").expect("title inner input");
    assert!(title_input["description"].is_null());
    assert!(!has_state(title_input, "invalid"));

    // 4. Read-only keeps focus while blocking edits and exposing read-only state.
    let (tx, ty) = rt.find("title-box").expect("title-box");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.update(|s, _| {
        s.title = rune::TextEdit::new("Fixed");
        s.read_only = true;
    });
    rt.frame(3.0 / 60.0);
    let tree = rt.accessibility_json();
    let title_input = node(node(&tree, "title-field").unwrap(), "input").unwrap();
    assert!(has_state(title_input, "read-only"));
    rt.key(KeyEvent::from(Key::Text("X".into())));
    rt.frame(4.0 / 60.0);
    assert_eq!(rt.state.title.text, "Fixed");

    // 5. Multiline TextArea built via build_textarea accepts newline insertion.
    let (nx, ny) = rt.find("notes-box").expect("notes-box");
    rt.pointer_down(nx, ny);
    rt.pointer_up(nx, ny);
    rt.frame(5.0 / 60.0);
    rt.key(KeyEvent::from(Key::Text("line1".into())));
    rt.key(KeyEvent::from(Key::Enter));
    rt.key(KeyEvent::from(Key::Text("line2".into())));
    rt.frame(6.0 / 60.0);
    assert_eq!(rt.state.notes.text, "line1\nline2");
}

#[test]
fn form_text_controls_preserve_aria_and_disabled_semantics_across_required_and_optional() {
    #[derive(Default)]
    struct Inputs {
        optional_input: rune::TextEdit,
        required_input: rune::TextEdit,
        optional_area: rune::TextEdit,
        required_area: rune::TextEdit,
        reason: rune::TextEdit,
        disabled: bool,
    }

    fn view(s: &Inputs, cx: &mut Cx<Inputs>) -> El {
        layout::render(cx, |_| {
            col()
                .w_full()
                .h_full()
                .child(form_text_input(
                    "opt-input",
                    &s.optional_input,
                    "Optional custom",
                    "Enter custom value",
                    Some("Optional hint"),
                    s.disabled,
                    false,
                    true,
                    |s: &mut Inputs| &mut s.optional_input,
                ))
                .child(form_text_input(
                    "req-input",
                    &s.required_input,
                    "Required custom",
                    "Enter value",
                    Some("Required hint"),
                    s.disabled,
                    true,
                    true,
                    |s: &mut Inputs| &mut s.required_input,
                ))
                .child(form_textarea(
                    "opt-area",
                    &s.optional_area,
                    "Optional details",
                    Some("Detail hint"),
                    s.disabled,
                    false,
                    false,
                    |s: &mut Inputs| &mut s.optional_area,
                ))
                .child(form_textarea(
                    "req-area",
                    &s.required_area,
                    "Required details",
                    None,
                    s.disabled,
                    true,
                    false,
                    |s: &mut Inputs| &mut s.required_area,
                ))
                .child(bounded_textarea(
                    "reason-box",
                    &s.reason,
                    "Reject reason",
                    "Why reject?",
                    s.disabled,
                    12,
                    |s: &mut Inputs| &mut s.reason,
                ))
        })
    }

    let mut rt = Runtime::new(Inputs::default(), view, (320.0, 480.0), Env::new(true, 1.0));
    rt.frame(0.0);
    let tree = rt.accessibility_json();

    let opt_in = node(node(&tree, "opt-input").expect("opt-input"), "input").expect("inner");
    assert_eq!(opt_in["name"], "Optional custom");
    assert_eq!(opt_in["description"].as_str(), Some("Optional hint"));
    assert!(has_state(opt_in, "invalid"));
    assert!(!has_state(opt_in, "required"));

    let req_in = node(node(&tree, "req-input").expect("req-input"), "input").expect("inner");
    assert_eq!(req_in["name"], "Required custom");
    assert_eq!(req_in["description"].as_str(), Some("Required hint"));
    assert!(has_state(req_in, "invalid"));
    assert!(has_state(req_in, "required"));

    let opt_area = node(node(&tree, "opt-area").expect("opt-area"), "input").expect("inner");
    assert_eq!(opt_area["name"], "Optional details");
    assert_eq!(opt_area["description"].as_str(), Some("Detail hint"));
    assert!(!has_state(opt_area, "required"));

    let req_area = node(node(&tree, "req-area").expect("req-area"), "input").expect("inner");
    assert_eq!(req_area["name"], "Required details");
    assert!(has_state(req_area, "required"));

    let reason_in = node(node(&tree, "reason-box").expect("reason-box"), "input").expect("inner");
    assert_eq!(reason_in["name"], "Reject reason");
    assert!(!has_state(reason_in, "disabled"));

    // Plain Enter is consumed without inserting a newline in compact form_text_input.
    let (ox, oy) = rt.find("opt-input").expect("opt-input bounds");
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(1.0 / 60.0);
    rt.key(KeyEvent::from(Key::Text("abc".into())));
    rt.key(KeyEvent::from(Key::Enter));
    rt.frame(2.0 / 60.0);
    assert_eq!(rt.state.optional_input.text, "abc");

    // Disabled state propagates to every migrated control and blocks edits.
    let (rx, ry) = rt.find("reason-box").expect("reason-box bounds");
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(2.5 / 60.0);
    rt.key(KeyEvent::from(Key::Text("ok".into())));
    rt.frame(2.75 / 60.0);
    assert_eq!(rt.state.reason.text, "ok");

    rt.update(|s, _| s.disabled = true);
    rt.frame(3.0 / 60.0);
    let tree = rt.accessibility_json();
    for key in [
        "opt-input",
        "req-input",
        "opt-area",
        "req-area",
        "reason-box",
    ] {
        let inner = node(node(&tree, key).unwrap(), "input").unwrap();
        assert!(has_state(inner, "disabled"), "{key} must expose disabled");
    }
    rt.key(KeyEvent::from(Key::Text("Z".into())));
    rt.frame(4.0 / 60.0);
    assert_eq!(rt.state.reason.text, "ok");
}

#[test]
fn form_number_input_exposes_a11y_states_and_preserves_partial_or_invalid_text() {
    #[derive(Default)]
    struct Numbers {
        decimal: rune::TextEdit,
        integer: rune::TextEdit,
        disabled: bool,
    }

    fn view(s: &Numbers, cx: &mut Cx<Numbers>) -> El {
        layout::render(cx, |_| {
            col()
                .w_full()
                .h_full()
                .child(form_number_input(
                    "opt-decimal",
                    &s.decimal,
                    "Ratio",
                    "0.5",
                    Some("Decimal hint"),
                    false,
                    s.disabled,
                    false,
                    true,
                    |s: &mut Numbers| &mut s.decimal,
                ))
                .child(form_number_input(
                    "req-integer",
                    &s.integer,
                    "Count",
                    "1",
                    Some("Integer hint"),
                    true,
                    s.disabled,
                    true,
                    false,
                    |s: &mut Numbers| &mut s.integer,
                ))
        })
    }

    let mut rt = Runtime::new(
        Numbers::default(),
        view,
        (320.0, 240.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();

    let dec_in = node(node(&tree, "opt-decimal").expect("opt-decimal"), "input").expect("inner");
    assert_eq!(dec_in["name"], "Ratio");
    assert_eq!(dec_in["description"].as_str(), Some("Decimal hint"));
    assert!(has_state(dec_in, "invalid"));
    assert!(!has_state(dec_in, "required"));

    let int_in = node(node(&tree, "req-integer").expect("req-integer"), "input").expect("inner");
    assert_eq!(int_in["name"], "Count");
    assert_eq!(int_in["description"].as_str(), Some("Integer hint"));
    assert!(!has_state(int_in, "invalid"));
    assert!(has_state(int_in, "required"));

    // Partial decimal entry ("-1.") stays intact on blur without clamping or reverting.
    let (dx, dy) = rt.find("opt-decimal").expect("opt-decimal bounds");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(1.0 / 60.0);
    rt.key(KeyEvent::from(Key::Text("-1.".into())));
    rt.frame(2.0 / 60.0);

    // Focusing the second field blurs opt-decimal; partial text must remain editable.
    let (ix, iy) = rt.find("req-integer").expect("req-integer bounds");
    rt.pointer_down(ix, iy);
    rt.pointer_up(ix, iy);
    rt.frame(3.0 / 60.0);
    assert_eq!(rt.state.decimal.text, "-1.");

    // Non-numeric text stays intact for form validation, and plain Enter does not add a newline.
    rt.key(KeyEvent::from(Key::Text("abc".into())));
    rt.key(KeyEvent::from(Key::Enter));
    rt.frame(4.0 / 60.0);
    assert_eq!(rt.state.integer.text, "abc");

    // Disabled state propagates and blocks further edits.
    rt.update(|s, _| s.disabled = true);
    rt.frame(5.0 / 60.0);
    let tree = rt.accessibility_json();
    for key in ["opt-decimal", "req-integer"] {
        let inner = node(node(&tree, key).unwrap(), "input").unwrap();
        assert!(has_state(inner, "disabled"), "{key} must expose disabled");
    }
    rt.key(KeyEvent::from(Key::Text("9".into())));
    rt.frame(6.0 / 60.0);
    assert_eq!(rt.state.integer.text, "abc");
}

#[test]
fn question_custom_textarea_keeps_newlines_utf16_budget_and_tab_focus() {
    #[derive(Default)]
    struct Custom {
        answer: rune::TextEdit,
    }

    fn view(s: &Custom, cx: &mut Cx<Custom>) -> El {
        layout::render(cx, |_| {
            col()
                .w_full()
                .h_full()
                .child(question_custom_textarea(
                    "custom-answer",
                    &s.answer,
                    "Custom answer",
                    "Type your own answer",
                    Some("Extra details"),
                    false,
                    true,
                    true,
                    |s: &mut Custom| &mut s.answer,
                ))
                .child(primary_button(
                    "submit-btn",
                    "Submit",
                    false,
                    |_: &mut Custom| {},
                ))
        })
    }

    let mut rt = Runtime::new(Custom::default(), view, (320.0, 280.0), Env::new(true, 1.0));
    rt.frame(0.0);

    // Focus and confirm plain Enter and Shift+Enter insert newlines (unlike compact editors).
    let (x, y) = rt.find("custom-answer").expect("custom-answer bounds");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    rt.key(KeyEvent::from(Key::Text("a".into())));
    rt.key(KeyEvent::from(Key::Enter));
    rt.key(KeyEvent::from(Key::Text("b".into())));
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    });
    rt.key(KeyEvent::from(Key::Text("c".into())));
    rt.frame(2.0 / 60.0);
    assert_eq!(rt.state.answer.text, "a\nb\nc");

    // Tab advances focus out of the editor instead of inserting a tab character.
    rt.key(KeyEvent::from(Key::Tab));
    rt.frame(3.0 / 60.0);
    let mut focused = None;
    rt.update(|_, tx| focused = tx.focused().map(str::to_owned));
    assert_eq!(focused.as_deref(), Some("submit-btn"));
    assert_eq!(rt.state.answer.text, "a\nb\nc");

    // Pasting near MAX_FORM_EDITOR_UTF16 preserves newlines and keeps suffix within budget.
    let expected = "A\nB😀z";
    let prefix = "x".repeat(MAX_FORM_EDITOR_UTF16 - expected.encode_utf16().count());
    rt.update(|s, tx| {
        s.answer = rune::TextEdit::new(format!("{prefix}z"));
        s.answer.focused = true;
        s.answer.set_caret(prefix.len());
        tx.focus("custom-answer", false);
    });
    rt.frame(4.0 / 60.0);
    rt.paste("A\r\nB😀!");
    rt.frame(5.0 / 60.0);
    assert_eq!(rt.state.answer.text.strip_prefix(&prefix), Some(expected));
    assert_eq!(
        rt.state.answer.text.encode_utf16().count(),
        MAX_FORM_EDITOR_UTF16
    );
}
