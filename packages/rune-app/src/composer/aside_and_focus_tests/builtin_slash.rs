use super::super::{mock_http::spawn_mock, send};
use super::*;
use crate::Message;
use rune::edit::TextEdit;
use serde_json::{Value, json};

fn user_prompt(id: &str, body: &str) -> crate::history::Row {
    Message {
        completed: true,
        id: id.into(),
        role: "user".into(),
        body: body.into(),
        usage: None,
        parts: vec![],
    }
    .into()
}

#[test]
fn pending_undo_blocks_a_new_prompt_until_settlement() {
    let mock = spawn_mock(|request, _| {
        if request.starts_with("GET /workspaces/ws_1/instance/api/session/ses_1 ") {
            return (409, "{}".into());
        }
        (404, "{}".into())
    });
    let (mut rt, _rx) = chat_runtime_with_backend(&mock.base, (960.0, 640.0));
    rt.update(|s, tx| {
        s.messages.push(user_prompt("msg_u1", "Previous prompt"));
        s.draft = TextEdit::new("/undo");
        send(s, tx, false);
        assert!(s.composer.builtin_slash.pending());
        s.draft.replace_text("Next prompt");
        assert!(!super::super::can_send(s));
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    assert!(super::super::can_send(&rt.state));
    assert_eq!(rt.state.draft.text, "Next prompt");
}

#[test]
fn undo_waits_for_invalidated_history_to_reload() {
    let (mut rt, _rx) = chat_runtime_with_backend("http://127.0.0.1:9/", (960.0, 640.0));
    let (mut reader, _lane) = crate::chat::reader::Reader::open();
    reader.install(false);
    rt.update(|s, _| {
        s.reader = Some(reader);
        s.messages.push(user_prompt("msg_u1", "Previous prompt"));
        s.draft = TextEdit::new("/undo");
        assert!(super::super::can_send(s));
        crate::chat::reader::invalidate(s);
        assert!(!super::super::can_send(s));
        s.reader.as_mut().unwrap().install(false);
        assert!(super::super::can_send(s));
    });
}

#[test]
fn undo_uses_session_order_when_the_window_already_excludes_the_boundary() {
    let (staged, target) = std::sync::mpsc::channel();
    let mock = spawn_mock(move |request, body| {
        if request.starts_with("GET /workspaces/ws_1/instance/api/session/ses_1 ") {
            let record = json!({"id":"ses_1","revert":{"messageID":"msg_b"}});
            return (200, json!({"data":record}).to_string());
        }
        if request.starts_with("POST /workspaces/ws_1/instance/api/session/ses_1/revert/stage ") {
            let stage: Value = serde_json::from_str(body).unwrap();
            staged.send(stage["messageID"].clone()).unwrap();
            return (200, json!({"data":stage}).to_string());
        }
        (404, "{}".into())
    });
    let (mut rt, _rx) = chat_runtime_with_backend(&mock.base, (960.0, 640.0));
    rt.update(|s, tx| {
        s.messages.push(user_prompt("msg_a", "First"));
        s.messages.push(user_prompt("msg_z", "Last visible"));
        s.transcript_display
            .messages
            .confirm_revert(Some("msg_b".into()));
        s.draft = TextEdit::new("/undo");
        send(s, tx, false);
        assert!(s.composer.builtin_slash.pending());
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    assert_eq!(target.try_recv().expect("stage POST"), "msg_z");
    assert!(rt.state.composer.builtin_slash.notice.is_none());
    assert_eq!(rt.state.draft.text, "Last visible");
}

#[test]
fn compact_redirect_is_not_a_success_receipt() {
    let (redirect, seen) = std::sync::mpsc::channel();
    let mock = spawn_mock(move |request, body| {
        if request.starts_with("POST /workspaces/ws_1/instance/api/session/ses_1/compact ") {
            redirect.send(body.to_owned()).unwrap();
            return (302, String::new());
        }
        (404, "{}".into())
    });
    let (mut rt, _rx) = chat_runtime_with_backend(&mock.base, (960.0, 640.0));
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/compact");
        send(s, tx, false);
        assert!(s.composer.builtin_slash.pending());
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    assert_eq!(seen.try_recv().expect("compact POST"), "{}");
    assert!(rt.state.composer.builtin_slash.notice.is_some());
}

#[test]
fn consumed_input_pasted_compact_uses_custom_command_after_builtin() {
    let (posted, compact) = std::sync::mpsc::channel();
    let mock = spawn_mock(move |request, body| {
        let location = json!({"directory":"/repo"});
        if request.starts_with("GET /workspaces/ws_1/instance/api/session/ses_1 ") {
            let session = json!({"id":"ses_1","location":location});
            return (200, json!({"data":session}).to_string());
        }
        if request.starts_with("GET /workspaces/ws_1/instance/api/command?") {
            let catalogue = json!({"location":location,"data":[{"name":"compact"}]});
            return (200, catalogue.to_string());
        }
        if request.starts_with("POST /workspaces/ws_1/instance/api/session/ses_1/compact ") {
            posted.send(body.to_owned()).unwrap();
            return (200, "{}".into());
        }
        (404, "{}".into())
    });
    let (mut rt, rx) = chat_runtime_with_backend(&mock.base, (960.0, 640.0));
    click(&mut rt, "composer");
    rt.paste("/compact");
    wait_until(&mut rt, |s| s.composer.picker.commands_settled());
    assert_eq!(
        rt.state.composer.picker.selected_command("/compact "),
        Some(("compact", ""))
    );
    press_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.draft.text, "/compact ");
    press_key(&mut rt, Key::Enter, Mods::default());
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    assert_eq!(compact.try_recv().expect("built-in compact POST"), "{}");
    assert!(rt.state.composer.builtin_slash.notice.is_none());
    assert!(rx.is_empty());
    assert!(rt.state.composer.recall.is_none());
    assert!(rt.state.draft.text.is_empty());

    click(&mut rt, "composer");
    rt.paste("/compact ");
    rt.frame(0.02);
    assert_eq!(rt.state.draft.text, "/compact ");
    assert!(!rt.state.composer.picker.open());
    assert!(super::super::can_send(&rt.state));
    press_key(&mut rt, Key::Enter, Mods::default());
    wait_until(&mut rt, |s| {
        !rx.is_empty()
            || s.composer.builtin_slash.pending()
            || s.composer.builtin_slash.notice.is_some()
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Slash { name, text, .. }) if name == "compact" && text.is_empty()
    ));
}
