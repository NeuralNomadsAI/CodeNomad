use super::*;
use crate::layout;
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, col, el};
use std::rc::Rc;

#[derive(Default)]
struct Demo {
    sends: usize,
    stops: usize,
    toggles: usize,
    disabled: bool,
}

fn demo_view(s: &Demo, _cx: &mut Cx<Demo>) -> El {
    let context = context_row().child(selector_trigger(
        Selector {
            key: "composer-model-selector",
            role: "button",
            aria_label: "Model: Test".into(),
            help: "Model",
            prefix: "Model:",
            value: "Test",
            show_prefix: true,
            open: false,
            disabled: s.disabled,
            weight: 1.0,
            compact: false,
        },
        |s: &mut Demo, _| s.toggles += 1,
    ));
    let trailing = trailing_actions(
        None,
        Some(voice_button(
            "Dictate",
            "Dictate".into(),
            VoiceButtonState::Idle,
            if s.disabled {
                VoiceButtonAction::Disabled
            } else {
                VoiceButtonAction::Press(Rc::new(|_: &mut Demo, _| {}))
            },
        )),
        more_trigger("More").build(false, None),
        stop_button(
            "Stop",
            "Stop session",
            "Stop session",
            s.disabled,
            |s: &mut Demo, _| {
                s.stops += 1;
            },
        ),
        send_button(
            "Send",
            Some("Send message"),
            "Send message".into(),
            false,
            s.disabled,
            |s: &mut Demo, _| s.sends += 1,
        ),
        None,
    );
    container_base("Prompt").child(footer_bar(context, trailing))
}

fn press(rt: &mut Runtime<Demo>, key: Key) {
    let ev = KeyEvent {
        key,
        mods: Mods::default(),
    };
    rt.key(ev.clone());
    rt.key_up(ev);
    rt.frame(0.02);
}

fn click(rt: &mut Runtime<Demo>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
}

#[test]
fn footer_icon_actions_and_selector_activate_once_and_respect_disabled() {
    let mut rt = Runtime::new(
        Demo::default(),
        demo_view,
        (800.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    click(&mut rt, "send");
    rt.update(|_, tx| tx.focus("send", true));
    rt.frame(0.0);
    press(&mut rt, Key::Enter);
    press(&mut rt, Key::Text(" ".into()));
    assert_eq!(rt.state.sends, 3);

    click(&mut rt, "composer-stop");
    rt.update(|_, tx| tx.focus("composer-stop", true));
    rt.frame(0.0);
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.stops, 2);

    click(&mut rt, "composer-model-selector");
    rt.update(|_, tx| tx.focus("composer-model-selector", true));
    rt.frame(0.0);
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.toggles, 2);

    rt.update(|s, _| s.disabled = true);
    rt.frame(0.0);
    click(&mut rt, "send");
    click(&mut rt, "composer-stop");
    click(&mut rt, "composer-model-selector");
    assert_eq!(
        (rt.state.sends, rt.state.stops, rt.state.toggles),
        (3, 2, 2)
    );
}

#[test]
fn voice_button_renders_spinner_when_transcribing_and_emits_hold_events() {
    #[derive(Default)]
    struct VoiceDemo {
        state: VoiceButtonState,
        events: Vec<VoiceHoldEvent>,
    }
    fn voice_view(s: &VoiceDemo, _: &mut Cx<VoiceDemo>) -> El {
        let state = s.state;
        container_base("Prompt").child(footer_bar(
            context_row(),
            trailing_actions(
                None,
                Some(voice_button(
                    "Dictate",
                    "Hold to dictate".into(),
                    state,
                    VoiceButtonAction::Hold(Rc::new(|s: &mut VoiceDemo, ev, _| {
                        s.events.push(ev);
                        true
                    })),
                )),
                more_trigger("More").build(false, None),
                stop_button("Stop", "Stop", "Stop", true, |_: &mut VoiceDemo, _| {}),
                send_button(
                    "Send",
                    None,
                    "Send".into(),
                    false,
                    true,
                    |_: &mut VoiceDemo, _| {},
                ),
                None,
            ),
        ))
    }

    let mut rt = Runtime::new(
        VoiceDemo::default(),
        voice_view,
        (600.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.find("composer-voice").is_some());
    assert!(rt.find("composer-voice-spinner").is_none());

    // Pointer down -> cancel -> PointerUp { cancelled: true }
    let (x, y) = rt.find("composer-voice").expect("voice button");
    rt.pointer_down(x, y);
    rt.frame(0.02);
    rt.cancel_pointer();
    rt.frame(0.02);
    assert_eq!(
        rt.state.events,
        vec![
            VoiceHoldEvent::PointerDown,
            VoiceHoldEvent::PointerUp { cancelled: true },
        ]
    );

    // Keyboard Space down -> repeat ignored -> key_up -> in-window blur
    rt.state.events.clear();
    rt.update(|_, tx| tx.focus("composer-voice", true));
    rt.frame(0.0);
    let space = KeyEvent {
        key: Key::Text(" ".into()),
        mods: Mods::default(),
    };
    rt.key(space.clone());
    rt.frame(0.02);
    rt.repeat_key(space.clone());
    rt.frame(0.02);
    rt.key_up(space);
    rt.frame(0.02);
    rt.update(|_, tx| tx.blur());
    rt.frame(0.02);
    assert_eq!(
        rt.state.events.get(..2),
        Some(
            [
                VoiceHoldEvent::KeyDown(VoiceHoldKey::Space),
                VoiceHoldEvent::KeyUp(VoiceHoldKey::Space),
            ]
            .as_slice()
        )
    );
    assert!(
        rt.state.events[2..]
            .iter()
            .all(|ev| *ev == VoiceHoldEvent::Blur)
            && !rt.state.events[2..].is_empty(),
        "in-window blur must emit VoiceHoldEvent::Blur, got {:?}",
        rt.state.events
    );

    // OS window deactivation (`window_focus(false)`) during Enter hold must emit Blur.
    rt.state.events.clear();
    rt.update(|_, tx| tx.focus("composer-voice", true));
    rt.frame(0.0);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(0.02);
    rt.window_focus(false);
    rt.frame(0.02);
    assert_eq!(
        rt.state.events,
        vec![
            VoiceHoldEvent::KeyDown(VoiceHoldKey::Enter),
            VoiceHoldEvent::Blur,
        ]
    );
    rt.window_focus(true);
    rt.frame(0.0);

    // Transcribing state renders animated spinner glyph instead of mic icon.
    rt.update(|s, _| s.state = VoiceButtonState::Transcribing);
    rt.frame(0.02);
    assert!(rt.find("composer-voice-spinner").is_some());
}

fn find_a11y_by_key<'a>(
    node: &'a rune::rune_json::Value,
    key: &str,
) -> Option<&'a rune::rune_json::Value> {
    if node.get("key").and_then(rune::rune_json::Value::as_str) == Some(key) {
        return Some(node);
    }
    node.get("children")
        .and_then(rune::rune_json::Value::as_array)?
        .iter()
        .find_map(|child| find_a11y_by_key(child, key))
}

#[test]
fn editor_slot_preserves_focus_enter_shift_enter_ime_and_active_descendant() {
    struct EditorDemo {
        draft: rune::TextEdit,
        sends: usize,
        active_item: Option<&'static str>,
    }

    fn editor_view(s: &EditorDemo, cx: &mut Cx<EditorDemo>) -> El {
        layout::render(cx, |_| {
            let mut input = layout::composer_input(&s.draft, "Write a prompt")
                .key("input")
                .label("Prompt")
                .on_edit(|s: &mut EditorDemo| &mut s.draft)
                .on_input_key(|s: &mut EditorDemo, ev, _| {
                    if s.draft.is_composing() {
                        return false;
                    }
                    if ev.key == Key::Enter {
                        if ev.mods.shift {
                            s.draft.insert("\n");
                        } else {
                            s.sends += 1;
                        }
                        return true;
                    }
                    false
                });
            if let Some(active) = s.active_item {
                input = input.active_descendant(active);
            }
            let field = layout::composer_field_with_status(
                input,
                crate::interruption::SessionLayout::default(),
                s.draft.focused,
                |_, _| {},
                None,
                None,
                false,
                None,
            )
            .key("composer");
            col()
                .w_full()
                .child(container_base("Prompt").child(editor_slot_focusable(
                    field,
                    s.draft.focused,
                    false,
                    |_: &mut EditorDemo, tx| tx.focus("composer", false),
                )))
                .children(s.active_item.map(|active| {
                    col()
                        .role("listbox")
                        .label("Suggestions")
                        .child(el().key(active).role("option").label("Item 0"))
                }))
        })
    }

    let mut rt = Runtime::new(
        EditorDemo {
            draft: rune::TextEdit::new(""),
            sends: 0,
            active_item: Some("picker-item-0"),
        },
        editor_view,
        (640.0, 200.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Clicking the editor slot focuses the composer input.
    let (x, y) = rt.find("composer-editor-slot").expect("editor slot");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(rt.state.draft.focused);

    // Shift+Enter inserts a newline without submitting; plain typing appends text.
    rt.key(KeyEvent {
        key: Key::Text("hello".into()),
        mods: Mods::default(),
    });
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    });
    rt.key(KeyEvent {
        key: Key::Text("world".into()),
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(rt.state.draft.text, "hello\nworld");
    assert_eq!(rt.state.sends, 0);

    // Active IME preedit guards Enter so composition is not hijacked as submit.
    rt.ime(rune::edit::Ime::Preedit("ni".into(), None, Vec::new()));
    rt.frame(0.0);
    assert!(rt.state.draft.is_composing());
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(rt.state.sends, 0);

    // Clearing IME preedit restores normal Enter submit.
    rt.ime(rune::edit::Ime::Preedit(String::new(), None, Vec::new()));
    rt.frame(0.0);
    assert!(!rt.state.draft.is_composing());
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(rt.state.sends, 1);

    // Accessibility tree exposes container group and activeDescendant on the composer input.
    let tree = rt.accessibility_json();
    let container = find_a11y_by_key(&tree, "session-composer").expect("composer container");
    assert_eq!(container["role"], "group");
    assert_eq!(container["name"], "Prompt");
    let input = find_a11y_by_key(&tree, "input").expect("composer input");
    assert_eq!(input["activeDescendant"], "picker-item-0");
}
