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

#[test]
fn user_message_jump_and_clear_input_work_from_transcript_focus_and_respect_guards() {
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
    s.messages = vec![
        user_message("u1", "first user"),
        user_message("u2", "second user"),
        user_message("u3", "third user"),
    ];
    s.draft.replace_text("draft from transcript");
    s.revision += 1;

    let mut rt = project_runtime(s);

    // Focus the transcript ("history"), not the composer.
    rt.update(|s, tx| {
        s.draft.focused = false;
        tx.focus("history", true);
    });
    settle(&mut rt);
    assert!(!rt.state.draft.focused);
    assert!(crate::chat::reading::can_jump_user(&rt.state, true));
    assert!(!crate::chat::reading::can_jump_user(&rt.state, false));

    // Default Alt+ArrowUp (Cmd+Option+ArrowUp on macOS) jumps from transcript focus.
    send_key(&mut rt, Key::Up, jump_mods());
    assert_eq!(
        rt.state
            .transcript_display
            .reading()
            .jump_target(),
        Some("u3")
    );

    // Holding Alt+ArrowUp (key repeat) must not repeat the jump.
    rt.repeat_key(KeyEvent {
        key: Key::Up,
        mods: jump_mods(),
    });
    settle(&mut rt);
    assert_eq!(
        rt.state
            .transcript_display
            .reading()
            .jump_target(),
        Some("u3")
    );

    // A fresh Alt+ArrowUp steps to u2, and Alt+ArrowDown steps back to u3.
    send_key(&mut rt, Key::Up, jump_mods());
    assert_eq!(
        rt.state
            .transcript_display
            .reading()
            .jump_target(),
        Some("u2")
    );
    send_key(&mut rt, Key::Down, jump_mods());
    assert_eq!(
        rt.state
            .transcript_display
            .reading()
            .jump_target(),
        Some("u3")
    );

    // Popup/combobox triggers keep Alt+ArrowUp/Down instead of jumping.
    rt.update(|_, tx| tx.focus("composer-agent-selector", true));
    settle(&mut rt);
    send_key(&mut rt, Key::Up, jump_mods());
    assert_eq!(
        rt.state
            .transcript_display
            .reading()
            .jump_target(),
        Some("u3")
    );

    // Mod+K (clear-input) works from transcript focus and focuses the composer.
    rt.update(|s, tx| {
        s.draft.focused = false;
        tx.focus("history", true);
    });
    settle(&mut rt);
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
    send_key(&mut rt, Key::Command('k'), primary_mods(false));
    assert_eq!(rt.state.draft.text, "override draft");
    send_key(&mut rt, Key::Up, jump_mods());
    assert_eq!(
        rt.state
            .transcript_display
            .reading()
            .jump_target(),
        Some("u3")
    );
    send_key(&mut rt, Key::Function(2), Mods::default());
    assert_eq!(
        rt.state
            .transcript_display
            .reading()
            .jump_target(),
        Some("u2")
    );
}

#[test]
fn clear_input_and_selectors_respect_file_editor_and_no_session_draft() {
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
    s.messages = vec![
        user_message("u1", "first"),
        user_message("u2", "second"),
    ];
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

    // While focused in the workspace code editor, neither Mod+K nor Alt+ArrowUp steals focus/state.
    send_key(&mut rt, Key::Command('k'), primary_mods(false));
    assert_eq!(rt.state.draft.text, "keep me while editing file");
    send_key(&mut rt, Key::Up, jump_mods());
    assert!(
        rt.state
            .transcript_display
            .reading()
            .jump_target()
            .is_none()
    );
}
