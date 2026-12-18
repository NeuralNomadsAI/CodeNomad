use super::super::{btw, mock_http::spawn_mock, send};
use super::*;
use crate::strings::t;
use rune::edit::TextEdit;
use serde_json::json;

#[test]
fn disabled_aside_shortcut_keeps_the_previous_answer() {
    let (mut rt, _rx) = chat_runtime_with_backend("http://127.0.0.1:9/", (960.0, 640.0));
    rt.update(|s, tx| {
        crate::settings::fixture_shortcuts(s, json!({"aside-send": []}));
        assert!(btw::launch(s, "", tx));
        s.composer.aside.answer = "First answer".into();
        s.composer.aside.question.replace_text("Second question");
    });
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(rt.state.composer.aside.question.focused);
    assert_eq!(rt.state.composer.aside.answer, "First answer");
    press_key(
        &mut rt,
        Key::Enter,
        Mods {
            ctrl: !cfg!(target_os = "macos"),
            cmd: cfg!(target_os = "macos"),
            logo: cfg!(target_os = "macos"),
            ..Mods::default()
        },
    );
    assert_eq!(rt.state.composer.aside.answer, "First answer");
}

#[test]
fn btw_floats_as_non_modal_overlay_with_links_code_blocks_description_and_error_states() {
    let mock = spawn_mock(|_, body| {
        if body.contains("rate-limit-case") {
            return (
                429,
                json!({ "error": { "message": "Rate limit exceeded" } }).to_string(),
            );
        }
        if body.contains("opaque-error-case") {
            return (500, String::new());
        }
        if body.contains("slow-case") {
            thread::sleep(Duration::from_millis(600));
            return (200, json!({ "text": "Late answer" }).to_string());
        }
        (
            200,
            json!({
                "text": "See [Docs](https://example.com/docs).\n\n```rust\nfn hi() {}\n```\n\n```diff\n-old\n+new\n```"
            })
            .to_string(),
        )
    });

    let (mut rt, _rx) = chat_runtime_with_backend(&mock.base, (1280.0, 800.0));
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);

    let composer_before = rect(&rt, "session-composer");

    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw explain this");
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.aside.pending());
    rt.frame(0.02);

    // Overlay geometry: does not shift composer, positioned ~15vh from top and right-aligned.
    let composer_after = rect(&rt, "session-composer");
    assert!(
        (composer_after[1] - composer_before[1]).abs() < 1.0,
        "floating btw overlay must not push the composer (before={composer_before:?}, after={composer_after:?})"
    );
    let win = rect(&rt, "composer-btw-window");
    assert!(
        (win[1] - 120.0).abs() <= 2.0,
        "btw window top should be ~15vh (120px on 800px), got {:?}",
        win
    );
    let right_gap = 1280.0 - (win[0] + win[2]);
    assert!(
        (8.0..=20.0).contains(&right_gap),
        "btw window should align to inline-end margin (got right_gap={right_gap}, rect={win:?})"
    );
    assert!(
        (440.0..=576.5).contains(&win[2]),
        "width should match ~36rem: {win:?}"
    );
    assert!(win[3] <= 600.5, "max-height <= 75dvh (600px): {win:?}");

    // Accessible dialog metadata (no visible inline description prose), clickable link, and fenced code block actions.
    let elements = rt.elements();
    assert!(
        elements
            .iter()
            .all(|el| el.key.as_deref() != Some("composer-btw-description")),
        "btw dialog must not render inline explanatory description prose"
    );
    let tree = rt.accessibility_json();
    let dialog = node(&tree, "composer-btw-window").expect("btw dialog node");
    assert_eq!(
        dialog["description"],
        t("promptInput.btw.commandDescription")
    );
    assert!(
        elements.iter().any(|el| el.role == "link"),
        "clickable link must be rendered inside btw answer"
    );
    assert!(
        rt.find("composer-btw-code-0-copy").is_some()
            && rt.find("composer-btw-code-0-wrap").is_some(),
        "fenced code block must include copy and wrap buttons"
    );
    click(&mut rt, "composer-btw-code-0-copy");
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some("fn hi() {}")
    );
    click(&mut rt, "composer-btw-code-0-wrap");
    assert!(
        rt.find("composer-btw-diff-0-copy").is_some(),
        "fenced diff block must render copy button"
    );
    let expected_diff_label = t("toolCall.diff.label").to_ascii_uppercase();
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.text.as_deref() == Some(expected_diff_label.as_str())),
        "fenced diff block must use localized toolCall.diff.label ({expected_diff_label})"
    );
    click(&mut rt, "composer-btw-diff-0-copy");
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some("-old\n+new")
    );

    // Narrow viewport clamps floating /btw overlay width strictly inside viewport bounds.
    rt.set_viewport((360.0, 640.0), 1.0);
    rt.frame(0.02);
    rt.frame(0.02);
    let narrow_win = rect(&rt, "composer-btw-window");
    assert!(
        narrow_win[0] >= 0.0 && narrow_win[0] + narrow_win[2] <= 360.5 && narrow_win[2] < 360.0,
        "narrow viewport must clamp btw overlay inside 360px: {narrow_win:?}"
    );
    rt.set_viewport((1280.0, 800.0), 1.0);
    rt.frame(0.02);
    rt.frame(0.02);

    // Escape yields while a higher-layer overlay or IME composition is active, even when focus is inside /btw.
    rt.update(|s, tx| {
        s.shell.header_menu_open = true;
        tx.focus("composer-btw-answer", true);
    });
    rt.frame(0.02);
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(
        rt.state.composer.aside.open,
        "Escape must not dismiss /btw underneath a higher overlay"
    );
    rt.update(|s, tx| {
        s.shell.header_menu_open = false;
        tx.focus("composer-btw-question", true);
    });
    rt.frame(0.02);
    rt.ime(rune::edit::Ime::Preedit("にほ".into(), None, Vec::new()));
    rt.frame(0.02);
    assert!(
        rt.state.composer.aside.question.is_composing(),
        "question input must enter IME composition"
    );
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(
        rt.state.composer.aside.open,
        "Escape must not dismiss /btw while IME composition is active in question input"
    );
    rt.ime(rune::edit::Ime::Preedit(String::new(), None, Vec::new()));
    rt.frame(0.02);

    // RTL locale aligns the floating /btw overlay to the inline-end (left) edge.
    rt.update(|s, _| {
        crate::settings::fixture_settings(s, json!({ "locale": "he" }));
    });
    rt.frame(0.02);
    let rtl_win = rect(&rt, "composer-btw-window");
    assert!(
        (8.0..=20.0).contains(&rtl_win[0]),
        "btw window should align to left inline-end margin in RTL (got {rtl_win:?})"
    );
    rt.update(|s, _| {
        crate::settings::fixture_settings(s, json!({ "locale": "en" }));
    });
    rt.frame(0.02);

    // Offline guard: btw::ask while offline keeps the existing answer and starts no request.
    rt.update(|s, tx| {
        s.stream_offline = true;
        btw::ask(s, tx);
    });
    rt.frame(0.02);
    assert!(!rt.state.composer.aside.pending());
    assert!(!rt.state.composer.aside.answer.is_empty());
    rt.update(|s, _| s.stream_offline = false);
    rt.frame(0.02);

    // Non-modal: clicking the composer keeps the floating /btw window open.
    click(&mut rt, "composer");
    assert!(rt.state.composer.aside.open);
    assert!(rt.find("composer-btw-window").is_some());

    // Closing /btw while focus is outside the window keeps external focus instead of stealing it.
    rt.update(|_, tx| tx.focus("history", false));
    rt.frame(0.02);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("history"));
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.composer.aside.open);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("history"));

    // Answer region is focusable, and Escape inside /btw closes it and returns focus to composer.
    rt.update(|s, _| {
        s.composer.aside.open = true;
    });
    rt.frame(0.02);
    rt.update(|_, tx| tx.focus("composer-btw-answer", true));
    rt.frame(0.02);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("composer-btw-answer"));
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.composer.aside.open);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("input"));

    // Server error detail is surfaced directly; opaque HTTP errors fall back to promptInput.btw.failed.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw rate-limit-case");
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.aside.pending());
    rt.frame(0.02);
    assert_eq!(
        rt.state.composer.aside.error_text().as_deref(),
        Some("Rate limit exceeded")
    );
    assert!(
        rt.elements().iter().any(|el| {
            el.key.as_deref() == Some("composer-btw-error")
                && el.text.as_deref() == Some("Rate limit exceeded")
        }),
        "detailed error must display in composer-btw-error"
    );

    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw opaque-error-case");
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.aside.pending());
    rt.frame(0.02);
    assert_eq!(
        rt.state.composer.aside.error_text().as_deref(),
        Some(t("promptInput.btw.failed"))
    );

    // Cancelling an in-flight question returns focus to the question input; going offline also cancels cleanly.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw slow-case");
        send(s, tx, false);
    });
    rt.frame(0.02);
    assert!(rt.state.composer.aside.pending());
    click(&mut rt, "composer-btw-cancel");
    assert!(!rt.state.composer.aside.pending());
    assert!(rt.state.composer.aside.open);
    assert_eq!(rt.state.composer.aside.question.text, "slow-case");
    assert_eq!(focused_key(&mut rt).as_deref(), Some("input"));

    rt.update(|s, tx| {
        btw::ask(s, tx);
    });
    rt.frame(0.02);
    assert!(rt.state.composer.aside.pending());
    rt.update(|s, _| s.stream_offline = true);
    rt.frame(0.02);
    assert!(!rt.state.composer.aside.pending());
}

#[test]
fn btw_wrap_after_a_deep_heading_only_toggles_the_second_code_block() {
    let (mut rt, _rx) = chat_runtime_with_backend("http://127.0.0.1:9/", (1280.0, 1200.0));
    rt.update(|s, tx| {
        assert!(btw::launch(s, "", tx));
        s.composer.aside.answer = format!(
            "```text\nshort\n```\n\n##### Suite\n\n```text\n{}\n```",
            "long line ".repeat(20)
        );
    });
    rt.frame(0.02);
    rt.frame(0.02);
    let wraps = |rt: &Runtime<State>| {
        let mut buttons: Vec<_> = rt
            .elements()
            .into_iter()
            .filter(|el| {
                !el.exiting
                    && el.key.as_deref().is_some_and(|key| {
                        key.starts_with("composer-btw-code-") && key.ends_with("-wrap")
                    })
            })
            .collect();
        buttons.sort_by(|a, b| a.rect[1].total_cmp(&b.rect[1]));
        assert_eq!(buttons.len(), 2);
        buttons
    };
    let before = rect(&rt, "composer-btw-answer")[3];
    let [x, y, w, h] = wraps(&rt)[1].rect;
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    rt.frame(0.02);
    rt.frame(0.02);
    let buttons = wraps(&rt);
    assert_eq!(
        [buttons[0].label.as_deref(), buttons[1].label.as_deref()],
        [
            Some(t("markdown.codeBlock.wrap.disable")),
            Some(t("markdown.codeBlock.wrap.enable")),
        ]
    );
    assert!(rect(&rt, "composer-btw-answer")[3] < before);
}
