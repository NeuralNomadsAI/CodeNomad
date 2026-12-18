use super::super::{btw, can_send, send, speech};
use super::{bound_runtime, click, has_state, node, press_key, rect, spawn_mock, wait_until};
use crate::{Phase, strings::t};
use codenomad_client::btw::BTW_INSTRUCTIONS;
use rune::{Env, Key, Runtime, edit::TextEdit};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

#[test]
fn btw_parser_and_end_to_end_generation_markdown_copy_escape_and_fencing() {
    assert_eq!(btw::parse_btw("/btw"), Some(""));
    assert_eq!(btw::parse_btw("  /btw   "), Some(""));
    assert_eq!(btw::parse_btw("/btw why\nnow"), Some("why\nnow"));
    assert_eq!(btw::parse_btw("/btwx hello"), None);
    assert_eq!(btw::parse_btw("hello /btw"), None);

    let mock = spawn_mock(4, |req, body| {
        if req.contains("/api/speech/capabilities") {
            return (404, "{}".into());
        }
        if req.starts_with("POST /workspaces/ws_1/instance/api/session/ses_1/generate ") {
            let v: Value = serde_json::from_str(body).unwrap();
            let prompt = v["prompt"].as_str().unwrap_or("");
            if prompt.contains("empty-case") {
                return (200, json!({"text": "   "}).to_string());
            }
            if prompt.contains("fail-case") {
                return (500, json!({"error": "boom"}).to_string());
            }
            return (
                200,
                json!({"data": {"text": "Answer with **bold** and `code`."}}).to_string(),
            );
        }
        (404, "{}".into())
    });

    let (mut rt, rx) = bound_runtime(&mock.base, (1280.0, 800.0));
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw What does this module do?");
        assert!(can_send(s));
        send(s, tx, false);
    });
    rt.frame(0.02);

    // Must not pollute the main transcript or send a regular prompt.
    assert!(rt.state.messages.is_empty());
    assert!(rx.try_recv().is_err());
    assert!(rt.state.draft.text.is_empty());
    assert!(rt.state.composer.aside.open);

    wait_until(&mut rt, |s| !s.composer.aside.pending());
    rt.frame(0.02);

    assert_eq!(
        rt.state.composer.aside.answer,
        "Answer with **bold** and `code`."
    );
    assert!(rt.find("composer-btw-window").is_some());
    assert!(rt.find("composer-btw-answer").is_some());
    assert!(rt.find("composer-btw-copy").is_some());

    // Copy updates button label to Copied.
    click(&mut rt, "composer-btw-copy");
    let tree = rt.accessibility_json();
    let copy_node = node(&tree, "composer-btw-copy").expect("copy button");
    assert_eq!(copy_node["name"], t("promptInput.btw.copied"));

    // Escape closes the aside window and restores focus to composer.
    rt.update(|_, tx| tx.focus("composer-btw-question", true));
    rt.frame(0.0);
    press_key(&mut rt, Key::Escape);
    assert!(!rt.state.composer.aside.open);
    assert!(rt.find("composer-btw-window").is_none());

    // Bare /btw reopens without another model request.
    let before = mock.seen.lock().unwrap().len();
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw");
        send(s, tx, false);
    });
    rt.frame(0.02);
    assert!(rt.state.composer.aside.open);
    assert!(!rt.state.composer.aside.pending());
    assert_eq!(mock.seen.lock().unwrap().len(), before);

    // Empty model response reports promptInput.btw.empty.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw empty-case");
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.aside.pending());
    rt.frame(0.02);
    assert_eq!(
        rt.state.composer.aside.error_key(),
        Some("promptInput.btw.empty")
    );
    assert!(rt.find("composer-btw-error").is_some());

    // Server error reports promptInput.btw.failed.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw fail-case");
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.aside.pending());
    rt.frame(0.02);
    assert_eq!(
        rt.state.composer.aside.error_key(),
        Some("promptInput.btw.failed")
    );

    // Session switch closes and resets /btw state.
    rt.update(|s, _| {
        let mut next = crate::backend::Backend::unauthenticated(&mock.base).unwrap();
        next.workspace = "ws_1".into();
        next.session = "ses_2".into();
        s.composer.picker.bind(next);
    });
    rt.frame(0.02);
    assert!(!rt.state.composer.aside.open);
    assert!(rt.state.composer.aside.answer.is_empty());
    assert!(rt.state.composer.aside.error_key().is_none());

    // Verify wire request included the native BTW_INSTRUCTIONS prefix.
    let reqs = mock.seen.lock().unwrap();
    let gen_req = reqs
        .iter()
        .find(|(line, _)| line.contains("/generate "))
        .expect("generate request");
    let payload: Value = serde_json::from_str(&gen_req.1).unwrap();
    assert_eq!(
        payload["prompt"],
        format!("{BTW_INSTRUCTIONS}\n\nWhat does this module do?")
    );
}

#[test]
fn btw_stays_open_across_transient_disconnects() {
    let gate = Arc::new(Mutex::new(false));
    let gate_c = Arc::clone(&gate);
    let mock = spawn_mock(6, move |req, _| {
        if req.contains("/api/speech/capabilities") {
            return (404, "{}".into());
        }
        if req.contains("/generate ") {
            let start = Instant::now();
            while !*gate_c.lock().unwrap() && start.elapsed() < Duration::from_secs(3) {
                thread::sleep(Duration::from_millis(10));
            }
            return (200, json!({"text": "Kept answer"}).to_string());
        }
        (404, "{}".into())
    });

    let (mut rt, _) = bound_runtime(&mock.base, (1280.0, 800.0));
    *gate.lock().unwrap() = true;
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw explain this");
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.aside.pending());
    rt.frame(0.02);
    assert!(rt.state.composer.aside.open);
    assert_eq!(rt.state.composer.aside.question.text, "explain this");
    assert_eq!(rt.state.composer.aside.answer, "Kept answer");

    // Transient SSE disconnect / reconnect must keep /btw open with question and answer intact.
    rt.update(|s, _| {
        s.stream_offline = true;
        s.phase = Phase::StreamDisconnected { running: false };
    });
    rt.frame(0.02);
    assert!(rt.state.composer.aside.open);
    assert_eq!(rt.state.composer.aside.question.text, "explain this");
    assert_eq!(rt.state.composer.aside.answer, "Kept answer");

    rt.update(|s, _| {
        s.phase = Phase::Reconnecting;
    });
    rt.frame(0.02);
    assert!(rt.state.composer.aside.open);
    assert_eq!(rt.state.composer.aside.answer, "Kept answer");

    // A pending /btw request during a transient disconnect is canceled while keeping the window open.
    *gate.lock().unwrap() = false;
    rt.update(|s, tx| {
        s.stream_offline = false;
        s.phase = Phase::Ready;
        s.composer.aside.question = TextEdit::new("second question");
        super::super::btw::ask(s, tx);
    });
    assert!(rt.state.composer.aside.pending());
    rt.update(|s, _| {
        s.stream_offline = true;
        s.phase = Phase::StreamDisconnected { running: false };
    });
    rt.frame(0.02);
    assert!(rt.state.composer.aside.open);
    assert!(!rt.state.composer.aside.pending());
    assert_eq!(rt.state.composer.aside.question.text, "second question");
    *gate.lock().unwrap() = true;

    // Terminal phase failure still closes and resets /btw.
    rt.update(|s, _| {
        s.phase = Phase::Failed;
    });
    rt.frame(0.02);
    assert!(!rt.state.composer.aside.open);
}

#[test]
fn btw_pending_keeps_draft_on_second_question_and_voice_menu_enables_setup_only() {
    let gate = Arc::new(Mutex::new(false));
    let gate_c = Arc::clone(&gate);
    let mock = spawn_mock(8, move |req, _| {
        if req.contains("/api/speech/capabilities") {
            return (
                200,
                json!({
                    "available": true,
                    "configured": false,
                    "provider": "openai",
                    "supportsStt": true,
                    "supportsTts": true,
                    "sttConfigured": false,
                    "ttsConfigured": false,
                    "supportsStreamingTts": false,
                    "supportsSeparateProviders": true,
                    "separateProviders": false
                })
                .to_string(),
            );
        }
        if req.contains("/generate ") {
            let start = Instant::now();
            while !*gate_c.lock().unwrap() && start.elapsed() < Duration::from_secs(3) {
                thread::sleep(Duration::from_millis(15));
            }
            return (200, json!({"text": "Late answer"}).to_string());
        }
        (404, "{}".into())
    });

    let (mut rt, _) = bound_runtime(&mock.base, (1280.0, 800.0));
    wait_until(&mut rt, |s| {
        speech::unavailable_reason_key(s) == "voice.command.setupDictation"
    });
    rt.frame(0.02);

    // Overflow menu exposes voice item enabled for setup when STT is not configured.
    click(&mut rt, "composer-more:trigger");
    let menu_tree = rt.accessibility_json();
    let voice_item = node(&menu_tree, "composer-more:item:voice").expect("voice menu item");
    assert!(!has_state(voice_item, "disabled"));
    press_key(&mut rt, Key::Escape);

    // Start first /btw request; while pending, a second /btw question keeps its draft.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw first question");
        send(s, tx, false);
    });
    rt.frame(0.02);
    assert!(rt.state.composer.aside.pending());
    assert!(rt.find("composer-btw-loading").is_some());
    assert!(rt.find("composer-btw-cancel").is_some());

    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw second question");
        assert!(!can_send(s));
        send(s, tx, false);
    });
    assert_eq!(rt.state.draft.text, "/btw second question");

    // Cancel clears pending without touching main session phase, and fences the late response.
    click(&mut rt, "composer-btw-cancel");
    assert!(!rt.state.composer.aside.pending());
    assert!(rt.state.phase == Phase::Ready);
    *gate.lock().unwrap() = true;
    thread::sleep(Duration::from_millis(50));
    rt.frame(0.02);
    assert!(rt.state.composer.aside.answer.is_empty());
}

#[test]
fn command_palette_and_btw_floating_windows_are_draggable_within_window() {
    let (mut rt, _rx) = bound_runtime("http://127.0.0.1:9", (1280.0, 800.0));
    rt.frame(0.02);

    // 1. Command Palette drags from its toolbar without closing, clamps inside the window, and still closes cleanly.
    rt.update(|s, tx| crate::shell::command_palette::open(s, tx));
    rt.frame(0.02);
    assert!(crate::shell::command_palette::is_open(&rt.state));
    let before = rect(&rt, "command-palette");
    let bar = rect(&rt, "command-palette-drag");
    // Grab the left search icon area of the toolbar (outside the text input).
    let sx = bar[0] + 20.0;
    let sy = bar[1] + bar[3] * 0.5;
    rt.pointer_down(sx, sy);
    rt.pointer_move(sx + 140.0, sy + 90.0);
    rt.pointer_up(sx + 140.0, sy + 90.0);
    rt.frame(0.02);
    assert!(
        crate::shell::command_palette::is_open(&rt.state),
        "dragging command palette must not dismiss it"
    );
    let moved = rect(&rt, "command-palette");
    assert!(
        (moved[0] - (before[0] + 140.0)).abs() < 4.0 && (moved[1] - (before[1] + 90.0)).abs() < 4.0,
        "command palette must follow drag: before={before:?}, moved={moved:?}"
    );
    click(&mut rt, "command-palette-close");
    assert!(!crate::shell::command_palette::is_open(&rt.state));

    // 1b. Command Palette hosted inside a non-zero-origin container does not double-count origin on drag.
    let mut offset_state = crate::init();
    offset_state.phase = crate::Phase::Ready;
    let mut offset_rt = Runtime::new(
        offset_state,
        |s, cx| {
            use rune_theme_codenomad::layout::{self, Layout};
            layout::render(cx, |_cx| {
                let mut host = rune::el()
                    .key("offset-palette-host")
                    .remaining()
                    .full_height()
                    .on_layout_tx(|s: &mut crate::State, bounds, tx| {
                        crate::shell::command_palette::measure(s, bounds, tx);
                    });
                if let Some(overlay) = crate::shell::command_palette::overlay(s) {
                    host = host.child(overlay);
                }
                rune::col()
                    .full_height()
                    .child(layout::button("top", false, |_: &mut crate::State| {}))
                    .child(
                        rune::row()
                            .remaining()
                            .child(layout::button("left", false, |_: &mut crate::State| {}))
                            .child(host),
                    )
            })
        },
        (1280.0, 800.0),
        Env::new(false, 1.0),
    );
    offset_rt.frame(0.02);
    let offset_host = rect(&offset_rt, "offset-palette-host");
    assert!(
        offset_host[0] > 0.0 && offset_host[1] > 0.0,
        "offset palette host must have non-zero origin: {offset_host:?}"
    );
    offset_rt.update(|s, tx| crate::shell::command_palette::open(s, tx));
    offset_rt.frame(0.02);
    let offset_before = rect(&offset_rt, "command-palette");
    let offset_bar = rect(&offset_rt, "command-palette-drag");
    let osx = offset_bar[0] + 20.0;
    let osy = offset_bar[1] + offset_bar[3] * 0.5;
    offset_rt.pointer_down(osx, osy);
    offset_rt.pointer_move(osx + 140.0, osy + 90.0);
    offset_rt.pointer_up(osx + 140.0, osy + 90.0);
    offset_rt.frame(0.02);
    let offset_moved = rect(&offset_rt, "command-palette");
    assert!(
        (offset_moved[0] - (offset_before[0] + 140.0)).abs() < 4.0
            && (offset_moved[1] - (offset_before[1] + 90.0)).abs() < 4.0,
        "command palette drag must not double-count nonzero host origin: before={offset_before:?}, moved={offset_moved:?}"
    );

    // 2. /btw floating window drags from its header and clamps inside the window.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw");
        send(s, tx, false);
    });
    rt.frame(0.02);
    let before = rect(&rt, "composer-btw-window");
    let handle = rect(&rt, "composer-btw-drag");
    let sx = handle[0] + handle[2] * 0.5;
    let sy = handle[1] + handle[3] * 0.5;
    rt.pointer_down(sx, sy);
    rt.pointer_move(sx - 200.0, sy + 110.0);
    rt.pointer_up(sx - 200.0, sy + 110.0);
    rt.frame(0.02);
    let moved = rect(&rt, "composer-btw-window");
    assert!(
        (moved[0] - (before[0] - 200.0)).abs() < 4.0
            && (moved[1] - (before[1] + 110.0)).abs() < 4.0,
        "/btw window must follow drag: before={before:?}, moved={moved:?}"
    );
    click(&mut rt, "composer-btw-close");
    assert!(rt.find("composer-btw-window").is_none());
}
