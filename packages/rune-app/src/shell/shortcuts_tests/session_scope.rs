use super::{primary_mods, project_runtime, send_key, settle, workspace_state};
use crate::{Phase, backend::Backend, settings, workspace};
use codenomad_client::Message;
use rune::{Key, KeyEvent, Mods};
use serde_json::json;
use std::sync::Arc;

fn jump_mods() -> Mods {
    if cfg!(target_os = "macos") {
        Mods {
            alt: true,
            ..primary_mods(false)
        }
    } else {
        Mods {
            alt: true,
            ..Mods::default()
        }
    }
}

fn user_message(id: &str, body: &str) -> Arc<Message> {
    Arc::new(Message {
        id: id.into(),
        role: "user".into(),
        completed: true,
        body: body.into(),
        usage: None,
        parts: Vec::new(),
    })
}

fn focused_key(rt: &rune::Runtime<crate::State>) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key)
}

fn jump_state() -> crate::State {
    let mut s = workspace_state(1);
    let backend = Backend {
        workspace: "ws-shortcuts".into(),
        session: "session-1".into(),
        ..Backend::unauthenticated("http://127.0.0.1:9/").unwrap()
    };
    workspace::bound(&mut s, &backend);
    let (handle, _stop_rx) = crate::agent::Handle::test_with_stop();
    let mut agent = crate::agent::Ui::new(handle);
    agent.known = true;
    agent.online = true;
    s.agent = Some(agent);
    s.phase = Phase::Ready;
    // Build an overflowing transcript so jumping actually moves the reading anchor and scroll position.
    let filler = "long transcript paragraph ".repeat(45);
    s.messages = vec![
        user_message("u1", &format!("first user {filler}")),
        user_message("u2", &format!("second user {filler}")),
        user_message("u3", &format!("third user {filler}")),
    ];
    s.draft.replace_text("draft from transcript");
    s.revision += 1;
    s
}

#[test]
fn user_message_jump_stays_with_the_focused_mobile_header_menu_trigger() {
    let mut rt = rune::Runtime::new(
        jump_state(),
        crate::view,
        (411.0, 914.0),
        rune::Env::new(true, 1.0),
    );
    rt.on_key = Some(crate::shell::keys);
    settle(&mut rt);
    let trigger = crate::shell::HEADER_MENU_TRIGGER;
    rt.update(|_, tx| tx.focus(trigger, true));
    settle(&mut rt);
    assert_eq!(focused_key(&rt).as_deref(), Some(trigger));
    // The jump would otherwise apply: the conversation is shown and has an earlier user message.
    assert!(crate::timeline::conversation_shown(&rt.state));
    assert!(crate::chat::reading::can_jump_user(&rt.state, true));
    // On this narrow layout the first jump targets the last user message, already clamped at
    // the bottom, so press three times: the transcript would have moved without the guard.
    let before = rt.state.transcript_display.reading().scroll_snapshot().1;
    for _ in 0..3 {
        send_key(&mut rt, Key::Up, jump_mods());
    }
    assert_eq!(
        rt.state.transcript_display.reading().scroll_snapshot().1,
        before,
        "Alt+Up must not leak through the focused header More button"
    );
    assert_eq!(focused_key(&rt).as_deref(), Some(trigger));

    // The same chords jump once the transcript has focus, so the guard above is what blocked it.
    rt.update(|s, tx| {
        s.draft.focused = false;
        tx.focus("history", true);
    });
    settle(&mut rt);
    assert_eq!(focused_key(&rt).as_deref(), Some("history"));
    for _ in 0..3 {
        send_key(&mut rt, Key::Up, jump_mods());
    }
    let after = rt.state.transcript_display.reading().scroll_snapshot().1;
    assert!(
        after < before - 1.0,
        "Alt+Up from transcript focus must jump upward on the same mobile layout: before={before}, after={after}"
    );
}

#[test]
fn user_message_jump_and_clear_input_work_from_transcript_focus_and_respect_guards() {
    let mut rt = project_runtime(jump_state());

    // Focus the transcript ("history"), not the composer.
    rt.update(|s, tx| {
        s.draft.focused = false;
        tx.focus("history", true);
    });
    settle(&mut rt);
    assert!(!rt.state.draft.focused);
    assert_eq!(focused_key(&rt).as_deref(), Some("history"));
    assert!(crate::chat::reading::can_jump_user(&rt.state, true));
    assert!(!crate::chat::reading::can_jump_user(&rt.state, false));

    // Default Alt+ArrowUp (Cmd+Option+ArrowUp on macOS) jumps from transcript focus and scrolls.
    let (_, initial_offset, max_scroll) = rt.state.transcript_display.reading().scroll_snapshot();
    assert!(
        max_scroll > 50.0,
        "transcript should overflow to verify real scroll landing, max_scroll={max_scroll}"
    );
    send_key(&mut rt, Key::Up, jump_mods());
    assert!(crate::chat::reading::can_jump_user(&rt.state, true));
    let (_, after_u3_offset, _) = rt.state.transcript_display.reading().scroll_snapshot();

    // Holding Alt+ArrowUp (key repeat) must not repeat the jump.
    rt.repeat_key(KeyEvent {
        key: Key::Up,
        mods: jump_mods(),
    });
    settle(&mut rt);
    assert_eq!(
        rt.state.transcript_display.reading().scroll_snapshot().1,
        after_u3_offset
    );

    // A fresh Alt+ArrowUp steps further up to u2 (lower scroll offset), and Alt+ArrowDown steps back down.
    send_key(&mut rt, Key::Up, jump_mods());
    let (_, after_u2_offset, _) = rt.state.transcript_display.reading().scroll_snapshot();
    assert!(
        after_u2_offset < initial_offset && after_u2_offset < after_u3_offset,
        "jumping up to u2 must scroll upward: initial={initial_offset}, u3={after_u3_offset}, u2={after_u2_offset}"
    );
    assert!(crate::chat::reading::can_jump_user(&rt.state, false));
    send_key(&mut rt, Key::Down, jump_mods());
    let (_, back_down_offset, _) = rt.state.transcript_display.reading().scroll_snapshot();
    assert!(
        back_down_offset > after_u2_offset,
        "jumping down to u3 must scroll downward: u2={after_u2_offset}, back={back_down_offset}"
    );

    // Popup/combobox triggers (including composer-more:trigger) keep Alt+ArrowUp/Down.
    for trigger in ["composer-agent-selector", "composer-more:trigger"] {
        rt.update(|_, tx| tx.focus(trigger, true));
        settle(&mut rt);
        assert_eq!(focused_key(&rt).as_deref(), Some(trigger));
        send_key(&mut rt, Key::Up, jump_mods());
        assert_eq!(
            rt.state.transcript_display.reading().scroll_snapshot().1,
            back_down_offset,
            "Alt+Up must not leak through focused trigger {trigger}"
        );
    }

    // Open More menu (via Enter on focused composer-more:trigger) blocks Mod+K from clearing the draft.
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(crate::composer::menu::more_open(&rt.state));
    send_key(&mut rt, Key::Command('k'), primary_mods(false));
    assert_eq!(rt.state.draft.text, "draft from transcript");
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(!crate::composer::menu::more_open(&rt.state));

    // Mod+K (clear-input) works from transcript focus and focuses the composer.
    rt.update(|s, tx| {
        s.draft.focused = false;
        tx.focus("history", true);
    });
    settle(&mut rt);
    assert_eq!(focused_key(&rt).as_deref(), Some("history"));
    send_key(&mut rt, Key::Command('k'), primary_mods(false));
    assert!(rt.state.draft.text.is_empty());

    // Custom overrides and [] disables apply from transcript focus as well.
    rt.update(|s, tx| {
        s.draft.replace_text("override draft");
        s.draft.focused = false;
        tx.focus("history", true);
        settings::fixture_shortcuts(
            s,
            json!({
                "user-message-prev": [{"key": "F2"}],
                "clear-input": []
            }),
        );
    });
    settle(&mut rt);
    let (_, before_override_jump, _) = rt.state.transcript_display.reading().scroll_snapshot();
    send_key(&mut rt, Key::Command('k'), primary_mods(false));
    assert_eq!(rt.state.draft.text, "override draft");
    send_key(&mut rt, Key::Up, jump_mods());
    let (_, after_disabled_jump, _) = rt.state.transcript_display.reading().scroll_snapshot();
    assert!(
        (after_disabled_jump - before_override_jump).abs() < 1.0,
        "disabled default Alt+Up must not jump: before={before_override_jump}, after={after_disabled_jump}"
    );
    send_key(&mut rt, Key::Function(2), Mods::default());
    assert!(
        rt.state.transcript_display.reading().scroll_snapshot().1 < before_override_jump - 1.0,
        "custom F2 override must jump upward from transcript focus"
    );
}

#[test]
fn clear_input_respects_file_editor_no_session_draft_and_direct_launch_chat() {
    let mut s = workspace_state(1);
    let backend = Backend {
        workspace: "ws-editor".into(),
        session: "session-1".into(),
        ..Backend::unauthenticated("http://127.0.0.1:9/").unwrap()
    };
    workspace::bound(&mut s, &backend);
    let mut files = crate::files::Ui::new(
        backend.clone(),
        "/repo".into(),
        s.reads.clone(),
        s.wake.clone(),
    )
    .with_documents(s.documents.clone(), "tab-0".into());
    files.online(true);
    files.open("main.rs".into());
    files.reader.scene(Ok(codenomad_client::files::Preview {
        workspace_id: backend.workspace,
        path: "main.rs".into(),
        bytes: b"fn main() {}\n".to_vec(),
        version: Some("v1".into()),
    }));
    files.document.poll(&mut files.reader);
    s.files = Some(files);
    s.messages = vec![user_message("u1", "first"), user_message("u2", "second")];
    s.draft.replace_text("keep me while editing file");
    s.phase = Phase::Ready;
    s.revision += 1;

    let mut rt = project_runtime(s);
    let input = rt
        .elements()
        .into_iter()
        .find(|node| node.path.contains("/file-editor/") && node.role == "textbox")
        .expect("mounted file-editor textbox");
    let [x, y, width, _height] = input.visible;
    rt.pointer_down(x + width / 2.0, y + 4.0);
    rt.pointer_up(x + width / 2.0, y + 4.0);
    settle(&mut rt);
    assert!(
        rt.elements()
            .iter()
            .any(|node| node.path.contains("/file-editor/") && node.focused),
        "file-editor textbox must be focused before testing guards"
    );

    // While focused in the workspace code editor, Mod+K does not clear the composer draft.
    send_key(&mut rt, Key::Command('k'), primary_mods(false));
    assert_eq!(rt.state.draft.text, "keep me while editing file");

    // In a no-session project draft (Screen::Launcher with no active session), Mod+K clears the
    // draft even when the composer is not focused, and moves focus to the composer.
    let mut no_session = workspace_state(1);
    no_session.show_launcher();
    no_session.commands = None;
    no_session.draft.replace_text("no-session draft");
    no_session.phase = Phase::Ready;
    assert!(no_session.no_session_composer_active());
    let mut no_session_rt = project_runtime(no_session);
    no_session_rt.update(|s, tx| {
        s.draft.focused = false;
        rune_theme_codenomad::layout::clear_focus(tx);
    });
    settle(&mut no_session_rt);
    assert!(!no_session_rt.state.draft.focused);
    send_key(&mut no_session_rt, Key::Command('k'), primary_mods(false));
    assert!(no_session_rt.state.draft.text.is_empty());
    assert!(
        no_session_rt.state.draft.focused,
        "shell clear-input on no-session draft must focus the composer"
    );

    // Directly launched conversations (Screen::Chat { launcher: None }) retain Alt+Up/Down,
    // Mod+K, and Agent/Model/Thinking selector shortcuts even without project launcher state.
    let mut direct = crate::init();
    direct.screen = crate::screen::Screen::Chat { launcher: None };
    let (handle, _stop_rx) = crate::agent::Handle::test_with_stop();
    let mut agent = crate::agent::Ui::new(handle);
    agent.known = true;
    agent.online = true;
    direct.agent = Some(agent);
    direct.phase = Phase::Ready;
    let filler = "long transcript paragraph ".repeat(120);
    direct.messages = vec![
        user_message("d1", &format!("direct one {filler}")),
        user_message("d2", &format!("direct two {filler}")),
        user_message("d3", &format!("direct three {filler}")),
    ];
    direct.draft.replace_text("direct launch draft");
    direct.revision += 1;
    let mut direct_rt = project_runtime(direct);
    direct_rt.update(|s, tx| {
        s.draft.focused = false;
        tx.focus("history", true);
    });
    settle(&mut direct_rt);
    let (_, direct_bottom, direct_max) = direct_rt
        .state
        .transcript_display
        .reading()
        .scroll_snapshot();
    assert!(
        direct_max > 50.0,
        "direct-launch transcript should overflow to verify real scroll landing, max_scroll={direct_max}"
    );
    send_key(&mut direct_rt, Key::Up, jump_mods());
    send_key(&mut direct_rt, Key::Up, jump_mods());
    let (_, direct_up, _) = direct_rt
        .state
        .transcript_display
        .reading()
        .scroll_snapshot();
    assert!(
        direct_up < direct_bottom,
        "Alt+Up must scroll up in direct-launch chat: bottom={direct_bottom}, up={direct_up}"
    );
    send_key(&mut direct_rt, Key::Down, jump_mods());
    let (_, direct_down, _) = direct_rt
        .state
        .transcript_display
        .reading()
        .scroll_snapshot();
    assert!(
        direct_down > direct_up,
        "Alt+Down must scroll down in direct-launch chat: up={direct_up}, down={direct_down}"
    );
    send_key(&mut direct_rt, Key::Command('k'), primary_mods(false));
    assert!(direct_rt.state.draft.text.is_empty());
    send_key(&mut direct_rt, Key::Command('m'), primary_mods(true));
    assert!(
        direct_rt.state.agent.as_ref().is_some_and(|a| a.picker),
        "focus-model shortcut must still open model picker in direct-launch chat"
    );
}
