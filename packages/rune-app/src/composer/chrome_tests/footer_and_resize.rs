use super::{chat_runtime, click, help, holding_backend, node, press_key, rect};
use crate::{Message, Phase, strings::t, transport::Command};
use rune::{Key, KeyEvent, Mods, edit::TextEdit};
use serde_json::json;
use std::sync::Arc;

#[test]
fn footer_exposes_accessible_names_and_tooltips_for_navigation_stop_and_send() {
    let (mut rt, rx) = chat_runtime((960.0, 640.0));
    rt.update(|s, _| {
        s.phase = Phase::Streaming;
        let backend = holding_backend();
        let mut agent = crate::agent::Ui::new(crate::agent::start(backend, Arc::new(|| {})));
        agent.known = true;
        agent.online = true;
        agent.running = true;
        s.agent = Some(agent);
        s.messages = vec![
            Message {
                usage: None,
                completed: true,
                id: "m1".into(),
                role: "user".into(),
                body: "hello".into(),
                parts: vec![],
            }
            .into(),
        ];
        s.can_older = true;
        s.history_detached = true;
        s.draft = TextEdit::new("follow-up");
    });
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let oldest_node = node(&tree, "oldest").expect("oldest node");
    assert_eq!(
        oldest_node["name"],
        t("messageSection.scroll.toFirstAriaLabel")
    );
    let latest_node = node(&tree, "latest").expect("latest node");
    assert_eq!(latest_node["name"], t("rune.latest"));
    let stop_node = node(&tree, "composer-stop").expect("stop node");
    assert_eq!(stop_node["name"], t("rune.stop"));
    assert_eq!(
        stop_node["description"],
        t("promptInput.stopSession.ariaLabel")
    );
    assert_eq!(
        help(&rt, "composer-stop").as_deref(),
        Some(t("promptInput.stopSession.title"))
    );
    let send_node = node(&tree, "send").expect("send node");
    assert_eq!(send_node["name"], t("promptInput.overlay.send"));
    assert_eq!(send_node["description"], t("promptInput.send.ariaLabel"));
    assert!(
        help(&rt, "send")
            .as_deref()
            .is_some_and(|h| h.starts_with(t("promptInput.send.ariaLabel")))
    );

    // Queue follow-up preference keeps the visible Label in Name ("Send") and updates description/tooltip.
    rt.update(|s, _| {
        crate::settings::fixture_settings(s, json!({ "followUpBehavior": "queue" }));
    });
    rt.frame(0.0);
    let queued_tree = rt.accessibility_json();
    let queued_send = node(&queued_tree, "send").expect("send node");
    assert_eq!(queued_send["name"], t("promptInput.overlay.send"));
    assert_eq!(
        queued_send["description"],
        t("promptInput.send.queueAriaLabel")
    );
    assert!(
        help(&rt, "send")
            .as_deref()
            .is_some_and(|h| h.starts_with(t("promptInput.send.queueAriaLabel")))
    );

    // Re-attach history so Send is enabled, then keyboard Enter on Send submits the prompt.
    rt.update(|s, _| {
        s.history_detached = false;
    });
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("send", true));
    rt.frame(0.0);
    press_key(&mut rt, Key::Enter);
    let Command::Prompt(prompt) = rx.try_recv().expect("submitted prompt") else {
        panic!("expected prompt command");
    };
    assert_eq!(prompt.text, "follow-up");
    assert!(
        rx.try_recv().is_err(),
        "Enter on Send must activate exactly once"
    );
}

#[test]
fn co5_resize_handle_drag_and_keyboard_adjust_composer_height() {
    let (mut rt, _rx) = chat_runtime((960.0, 720.0));
    rt.frame(0.02);
    let handle_rect = rect(&rt, "composer-resize-handle");
    let before = rect(&rt, "composer");
    assert_eq!(
        help(&rt, "composer-resize-handle").as_deref(),
        Some(t("promptInput.resizeHandle.title"))
    );

    // Drag upward by 90px grows the composer height.
    let cx = handle_rect[0] + handle_rect[2] * 0.5;
    let cy = handle_rect[1] + handle_rect[3] * 0.5;
    rt.pointer_down(cx, cy);
    rt.frame(0.02);
    rt.pointer_move(cx, cy - 90.0);
    rt.frame(0.02);
    rt.pointer_up(cx, cy - 90.0);
    rt.frame(0.02);
    rt.frame(0.02);
    let after = rect(&rt, "composer");
    assert!(
        after[3] > before[3] + 40.0,
        "dragging resize handle up must grow composer height: before={before:?}, after={after:?}"
    );

    // Home resets custom height ratio back to default.
    rt.update(|_, tx| tx.focus("composer-resize-handle", true));
    rt.frame(0.02);
    press_key(&mut rt, Key::Home);
    rt.frame(0.02);
    assert!(rt.state.composer.height_ratio.is_none());
}

#[test]
fn composer_resize_handle_exposes_separator_aria_keyboard_bounds_and_escape_cancel() {
    let (mut rt, _rx) = chat_runtime((960.0, 720.0));
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    let handle = node(&tree, "composer-resize-handle").expect("composer resize handle a11y");
    assert_eq!(handle["role"], "splitter");
    assert_eq!(handle["orientation"], "horizontal");
    let range = handle["range"].as_array().expect("composer splitter range");
    assert_eq!(range.len(), 4);
    assert_eq!(range[3], json!(24.0));
    assert!(range[1].as_f64().unwrap() < range[2].as_f64().unwrap());

    // Keyboard Up / Shift+Up / End / Home step and reset composer height ratio.
    rt.update(|_, tx| tx.focus("composer-resize-handle", true));
    rt.frame(0.02);
    press_key(&mut rt, Key::Up);
    let after_fine = rt
        .state
        .composer
        .height_ratio
        .expect("fine step sets ratio");

    let shift_up = KeyEvent {
        key: Key::Up,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    };
    rt.key(shift_up.clone());
    rt.key_up(shift_up);
    rt.frame(0.02);
    let after_coarse = rt
        .state
        .composer
        .height_ratio
        .expect("coarse step sets ratio");
    assert!(after_coarse > after_fine);

    press_key(&mut rt, Key::End);
    let at_max = rt.state.composer.height_ratio.expect("End jumps to max");
    assert!(at_max >= after_coarse);

    press_key(&mut rt, Key::Home);
    assert!(rt.state.composer.height_ratio.is_none());

    // Pointer drag cancelled with Escape restores the pre-drag ratio (None).
    let handle_rect = rect(&rt, "composer-resize-handle");
    let cx = handle_rect[0] + handle_rect[2] * 0.5;
    let cy = handle_rect[1] + handle_rect[3] * 0.5;
    rt.pointer_down(cx, cy);
    rt.frame(0.02);
    rt.pointer_move(cx, cy - 80.0);
    rt.frame(0.02);
    assert!(rt.state.composer.height_ratio.is_some());
    press_key(&mut rt, Key::Escape);
    assert!(rt.state.composer.height_ratio.is_none());
}

#[test]
fn co6_co7_tapping_composer_focuses_editor_and_accepts_non_ascii_guillemets() {
    let (mut rt, _rx) = chat_runtime((960.0, 640.0));
    // Focus another control first to verify tapping "composer" steals focus cleanly.
    rt.update(|_, tx| tx.focus("composer-more:trigger", true));
    rt.frame(0.02);
    assert!(!rt.state.draft.focused);

    click(&mut rt, "composer");
    assert!(
        rt.state.draft.focused,
        "tapping composer must focus the composer editor"
    );
    let sample = "Essai banc réel Rune — réponds seulement « ok ».";
    for ch in sample.chars() {
        press_key(&mut rt, Key::Text(ch.to_string()));
    }
    assert_eq!(
        rt.state.draft.text, sample,
        "non-ASCII characters including guillemets « » must be preserved verbatim"
    );
}
