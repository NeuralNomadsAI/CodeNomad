use super::super::send;
use super::*;
use crate::Message;
use rune::edit::TextEdit;
use serde_json::json;

#[test]
fn sending_returns_a_scrolled_reader_to_the_end_once() {
    let (mut rt, rx) = chat_runtime_with_backend("http://127.0.0.1:9/", (1280.0, 800.0));
    let row = |id: String, role: &str| Message {
        completed: true,
        id,
        role: role.into(),
        body: "A paragraph long enough to fill the conversation.\nSecond line.\nThird line.".into(),
        usage: None,
        parts: vec![],
    };
    let settle = |rt: &mut Runtime<State>| {
        for _ in 0..16 {
            rt.frame(0.02);
        }
    };
    rt.update(|s, tx| {
        for i in 0..40 {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            s.messages.push(row(format!("m-{i}"), role).into());
        }
        tx.focus("history", false);
    });
    settle(&mut rt);
    press_key(&mut rt, Key::PageUp, Mods::default());
    settle(&mut rt);
    assert_eq!(rt.scroll_at_bottom("history"), Some(false));

    // Nothing was sent: the reader keeps their place.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("");
        send(s, tx, false);
    });
    settle(&mut rt);
    assert!(rx.try_recv().is_err());
    assert_eq!(rt.scroll_at_bottom("history"), Some(false));

    rt.update(|s, tx| {
        s.draft = TextEdit::new("New question");
        send(s, tx, false);
    });
    settle(&mut rt);
    assert!(rx.try_recv().is_ok());
    assert_eq!(rt.scroll_at_bottom("history"), Some(true));

    // Scrolling up again wins over whatever arrives next.
    press_key(&mut rt, Key::PageUp, Mods::default());
    settle(&mut rt);
    rt.update(|s, _| {
        s.messages.push(row("reply".into(), "assistant").into());
        s.revision += 1;
    });
    settle(&mut rt);
    assert_eq!(rt.scroll_at_bottom("history"), Some(false));
}

#[test]
fn desktop_send_focuses_conversation_stream_and_type_to_focus_resumes_composer() {
    let (mut rt, rx) = chat_runtime_with_backend("http://127.0.0.1:9/", (1280.0, 800.0));
    rt.update(|s, _| {
        for i in 0..40 {
            s.messages.push(
                Message {
                    completed: true,
                    id: format!("m-{i}"),
                    role: if i % 2 == 0 { "user" } else { "assistant" }.into(),
                    body: format!(
                        "Paragraph {i} with enough content to overflow the conversation viewport.\nSecond line of paragraph {i}.\nThird line of paragraph {i}."
                    ),
                    usage: None,
                    parts: vec![],
                }
                .into(),
            );
        }
    });
    for _ in 0..16 {
        rt.frame(0.02);
    }

    // Focus composer, type a prompt, and send on desktop.
    rt.update(|s, tx| {
        tx.focus("composer", false);
        s.draft = TextEdit::new("Hello transcript");
    });
    rt.frame(0.02);
    press_key(&mut rt, Key::Enter, Mods::default());
    assert!(rx.try_recv().is_ok());

    // Post-send focus lands on the conversation stream ("history"), not the composer.
    assert_eq!(focused_key(&mut rt).as_deref(), Some("history"));
    assert!(!rt.state.draft.focused);

    // Reading keys (Up, Down, PageUp, PageDown, Space) actually scroll "history" and never type into draft.
    let from_bottom = |rt: &mut Runtime<State>| {
        let (_, offset, max) = rt.state.transcript_display.reading_mut().scroll_snapshot();
        max - offset
    };
    let (_, at_bottom_offset, at_bottom_max) =
        rt.state.transcript_display.reading_mut().scroll_snapshot();
    assert!(
        at_bottom_max > 100.0 && at_bottom_offset > 0.0,
        "transcript must overflow and start scrolled near bottom: offset={at_bottom_offset} max={at_bottom_max}"
    );
    let at_bottom_gap = at_bottom_max - at_bottom_offset;
    press_key(&mut rt, Key::PageUp, Mods::default());
    for _ in 0..16 {
        rt.frame(0.02);
    }
    let after_page_up = from_bottom(&mut rt);
    assert!(
        after_page_up > at_bottom_gap + 10.0,
        "PageUp must scroll history up (before={at_bottom_gap}, after={after_page_up})"
    );
    press_key(&mut rt, Key::Up, Mods::default());
    rt.frame(0.02);
    let after_up = from_bottom(&mut rt);
    assert!(
        after_up > after_page_up,
        "Up must scroll history up (before={after_page_up}, after={after_up})"
    );
    press_key(&mut rt, Key::Down, Mods::default());
    rt.frame(0.02);
    let after_down = from_bottom(&mut rt);
    assert!(
        after_down < after_up,
        "Down must scroll history down (before={after_up}, after={after_down})"
    );
    press_key(&mut rt, Key::Text(" ".into()), Mods::default());
    rt.frame(0.02);
    let after_space = from_bottom(&mut rt);
    assert!(
        after_space < after_down,
        "Space must page history down (before={after_down}, after={after_space})"
    );
    press_key(&mut rt, Key::PageDown, Mods::default());
    rt.frame(0.02);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("history"));
    assert!(rt.state.draft.text.is_empty());

    // Open transient menu/popover blocks type-to-focus even when focus is on "history".
    rt.update(|s, _| {
        s.shell.header_menu_open = true;
    });
    rt.frame(0.02);
    press_key(&mut rt, Key::Text("q".into()), Mods::default());
    assert!(rt.state.draft.text.is_empty());
    rt.update(|s, _| {
        s.shell.header_menu_open = false;
    });
    rt.frame(0.02);

    // Modified keys (Ctrl+C) keep their keys and do not resume composer.
    press_key(
        &mut rt,
        Key::Text("c".into()),
        Mods {
            ctrl: true,
            ..Mods::default()
        },
    );
    assert_eq!(focused_key(&mut rt).as_deref(), Some("history"));
    assert!(rt.state.draft.text.is_empty());

    // Typing a printable character on "history" resumes the composer with that character.
    press_key(&mut rt, Key::Text("h".into()), Mods::default());
    assert_eq!(rt.state.draft.text, "h");
    assert!(rt.state.draft.focused);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("input"));

    // Pressing "!" from "history" when the draft is empty enters shell mode without inserting "!".
    rt.update(|s, tx| {
        s.draft.clear();
        s.draft.focused = false;
        tx.focus("history", false);
    });
    rt.frame(0.02);
    press_key(&mut rt, Key::Text("!".into()), Mods::default());
    assert!(rt.state.composer.shell_mode);
    assert!(rt.state.draft.text.is_empty());
    assert_eq!(focused_key(&mut rt).as_deref(), Some("input"));

    // Focused interactive controls (buttons/selectors) keep their keys.
    rt.update(|s, tx| {
        s.composer.shell_mode = false;
        s.draft.clear();
        s.draft.focused = false;
        tx.focus("composer-more:trigger", true);
    });
    rt.frame(0.02);
    press_key(&mut rt, Key::Text("x".into()), Mods::default());
    assert!(rt.state.draft.text.is_empty());
    assert_eq!(
        focused_key(&mut rt).as_deref(),
        Some("composer-more:trigger")
    );

    // Plain-key shortcut keeps its key rather than becoming draft text.
    rt.update(|s, tx| {
        crate::settings::fixture_settings(
            s,
            json!({
                "hotkeyOverrides": {
                    "open-command-palette": [{ "key": "k" }]
                }
            }),
        );
        tx.focus("history", false);
    });
    rt.frame(0.02);
    press_key(&mut rt, Key::Text("k".into()), Mods::default());
    assert!(rt.state.draft.text.is_empty());
    assert!(crate::shell::command_palette::is_open(&rt.state));
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(!crate::shell::command_palette::is_open(&rt.state));

    // Touch-only devices neither run type-to-focus nor move focus to "history" on send.
    let (mut touch_rt, touch_rx) =
        chat_runtime_with_backend("http://127.0.0.1:9/", (1280.0, 800.0));
    touch_rt.update(|s, tx| {
        s.shell.touch_override = true;
        tx.focus("history", false);
    });
    touch_rt.frame(0.02);
    press_key(&mut touch_rt, Key::Text("z".into()), Mods::default());
    assert!(touch_rt.state.draft.text.is_empty());

    touch_rt.update(|s, tx| {
        tx.focus("composer", false);
        s.draft = TextEdit::new("Touch prompt");
        send(s, tx, false);
    });
    touch_rt.frame(0.02);
    assert!(touch_rx.try_recv().is_ok());
    assert_ne!(
        focused_key(&mut touch_rt).as_deref(),
        Some("history"),
        "touch-only send must not move focus to conversation stream"
    );
}
