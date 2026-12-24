use super::super::{can_send, send, slash_builtin};
use super::{bound_runtime, spawn_mock, wait_until};
use crate::{Message, Phase, strings::t};
use rune::{Env, Runtime, edit::TextEdit};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

#[test]
fn review_actions_slash_compact_rejects_303() {
    use crate::files::test_http::{Http, wait};
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.composer.picker.bind(http.backend.clone());
        s.draft = TextEdit::new("/compact");
        let (wake, settled) = codenomad_client::bounded(1);
        s.wake = Arc::new(move || {
            let _ = wake.try_send(());
        });
        let mut rt = Runtime::new(s, |_, _| rune::el(), (800., 600.), Env::new(false, 1.));
        rt.update(|s, tx| send(s, tx, false));
        assert!(rt.state.composer.builtin_slash.pending());
        let compact = http.accept().await;
        assert!(
            compact
                .header
                .starts_with("POST /workspaces/owned/instance/api/session/session/compact ")
        );
        assert_eq!(compact.body, json!({}));
        compact
            .send(
                "HTTP/1.1 303 See Other\r\nLocation: /redirected\r\nContent-Type: application/json\r\n\
                 Content-Length: 2\r\nConnection: close\r\n\r\n",
                b"{}",
            )
            .await;
        wait(settled.recv()).await.unwrap();
        rt.update_if(slash_builtin::poll);
        assert!(!rt.state.composer.builtin_slash.pending());
        assert!(
            rt.state.composer.builtin_slash.notice.is_some(),
            "/compact accepted HTTP 303 as success"
        );
    });
}

#[test]
fn native_slash_commands_autocomplete_and_execute_compact_undo_redo_with_guards() {
    let mock = spawn_mock(8, |req, body| {
        if req.contains("/api/speech/capabilities") {
            return (404, "{}".into());
        }
        if req.starts_with("POST /workspaces/ws_1/instance/api/session/ses_1/compact ") {
            return (200, "{}".into());
        }
        if req.starts_with("GET /workspaces/ws_1/instance/api/session/ses_1 ") {
            return (
                200,
                json!({"data": {"id": "ses_1", "revert": null}}).to_string(),
            );
        }
        if req.starts_with("POST /workspaces/ws_1/instance/api/session/ses_1/revert/stage ") {
            let v: Value = serde_json::from_str(body).unwrap();
            return (
                200,
                json!({"data": {"messageID": v["messageID"]}}).to_string(),
            );
        }
        if req.starts_with("DELETE /workspaces/ws_1/instance/api/session/ses_1/revert ") {
            return (204, String::new());
        }
        (404, "{}".into())
    });

    let (mut rt, _rx) = bound_runtime(&mock.base, (1280.0, 800.0));

    // Slash picker exposes btw, compact, undo, redo without duplicating server entries.
    let (mut dedup_rt, _) = bound_runtime("http://127.0.0.1:9/", (1280.0, 800.0));
    dedup_rt.update(|s, _| {
        s.composer.picker.add_test_command("compact");
        s.composer.picker.add_test_command("review");
    });
    dedup_rt.update(|s, tx| {
        s.draft = TextEdit::new("/");
        super::super::view::changed(s, tx);
    });
    dedup_rt.frame(0.02);
    let labels: Vec<String> = dedup_rt
        .state
        .composer
        .picker
        .entries
        .iter()
        .map(|item| item.label().to_owned())
        .collect();
    assert_eq!(labels, vec!["btw", "review", "compact", "undo", "redo"]);

    // While session is Streaming, /compact, /undo, /redo are guarded off.
    rt.update(|s, _| {
        s.composer.picker.reset();
        s.phase = Phase::Streaming;
        s.draft = TextEdit::new("/compact");
    });
    assert!(!can_send(&rt.state));

    // Ready session executes /compact against POST .../compact.
    rt.update(|s, tx| {
        s.phase = Phase::Ready;
        s.draft = TextEdit::new("/compact");
        assert!(can_send(s));
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    rt.frame(0.02);
    assert!(rt.state.composer.builtin_slash.notice.is_none());

    // /undo stages revert on the last user message and restores its text into the draft.
    rt.update(|s, tx| {
        s.messages.push(
            Message {
                completed: true,
                id: "msg_u1".into(),
                role: "user".into(),
                body: "Restore this prompt".into(),
                usage: None,
                parts: vec![],
            }
            .into(),
        );
        s.draft = TextEdit::new("/undo");
        assert!(can_send(s));
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    rt.frame(0.02);
    assert_eq!(rt.state.draft.text, "Restore this prompt");
    assert!(rt.state.composer.builtin_slash.notice.is_none());

    // /redo with no staged revert (mock returns revert: null) reports localized failure notice.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/redo");
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    rt.frame(0.02);
    assert_eq!(
        rt.state.composer.builtin_slash.notice.as_deref(),
        Some(t("commands.redoLastMessage.failed.message"))
    );
    assert!(rt.find("composer-slash-notice").is_some());

    // /redo succeeds against a session with a staged revert boundary.
    let redo_mock = spawn_mock(4, |req, _| {
        if req.contains("/api/speech/capabilities") {
            return (404, "{}".into());
        }
        if req.starts_with("GET /workspaces/ws_1/instance/api/session/ses_1 ") {
            return (
                200,
                json!({"data": {"id": "ses_1", "revert": {"messageID": "msg_u1"}}}).to_string(),
            );
        }
        if req.starts_with("DELETE /workspaces/ws_1/instance/api/session/ses_1/revert ") {
            return (204, String::new());
        }
        (404, "{}".into())
    });
    let (mut redo_rt, _) = bound_runtime(&redo_mock.base, (1280.0, 800.0));
    redo_rt.update(|s, tx| {
        s.draft = TextEdit::new("/redo");
        assert!(slash_builtin::can_run(s, slash_builtin::BuiltinKind::Redo));
        send(s, tx, false);
    });
    wait_until(&mut redo_rt, |s| !s.composer.builtin_slash.pending());
    redo_rt.frame(0.02);
    assert!(redo_rt.state.composer.builtin_slash.notice.is_none());
    assert!(redo_mock.seen.lock().unwrap().iter().any(|(line, _)| {
        line.starts_with("DELETE /workspaces/ws_1/instance/api/session/ses_1/revert ")
    }));
}

#[test]
fn builtin_slash_guards_send_and_scopes_sync_errors() {
    // 1. Submitting /compact while streaming is a clean no-op (no spurious error notice).
    let (mut rt, _) = bound_runtime("http://127.0.0.1:9/", (1280.0, 800.0));
    rt.update(|s, tx| {
        s.phase = Phase::Streaming;
        s.draft = TextEdit::new("/compact");
        send(s, tx, false);
    });
    assert!(
        rt.state.composer.builtin_slash.notice.is_none(),
        "Enter on /compact while streaming must not show a spurious error notice"
    );

    // 2. Synchronous /undo error (no user messages) clears on draft edit and does not leak across sessions.
    rt.update(|s, tx| {
        s.phase = Phase::Ready;
        s.messages.clear();
        s.draft = TextEdit::new("/undo");
        send(s, tx, false);
    });
    assert!(
        rt.state.composer.builtin_slash.notice.is_some(),
        "synchronous /undo failure must show error notice"
    );
    rt.update(|s, tx| {
        s.draft = TextEdit::new("hello");
        super::super::view::changed(s, tx);
    });
    assert!(
        rt.state.composer.builtin_slash.notice.is_none(),
        "editing composer draft must clear builtin slash notice"
    );

    // Trigger synchronous /undo error again, then enter shell mode -> notice must clear.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/undo");
        send(s, tx, false);
    });
    assert!(rt.state.composer.builtin_slash.notice.is_some());
    rt.update(|s, tx| {
        s.draft.clear();
        super::super::view::enter_shell_mode(s, tx);
    });
    assert!(
        rt.state.composer.builtin_slash.notice.is_none(),
        "entering shell mode must clear builtin slash notice"
    );

    // Same when entering shell mode via typing `!` on an empty draft.
    rt.update(|s, tx| {
        s.composer.exit_shell_mode();
        s.draft = TextEdit::new("/undo");
        send(s, tx, false);
    });
    assert!(rt.state.composer.builtin_slash.notice.is_some());
    rt.update(|s, _| {
        s.draft.clear();
    });
    rt.frame(0.02);
    rt.update(|_, tx| tx.focus("composer", false));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Text("!".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(rt.state.composer.shell_mode);
    assert!(
        rt.state.composer.builtin_slash.notice.is_none(),
        "typing ! to enter shell mode must clear builtin slash notice"
    );

    // Trigger synchronous /undo error again, then switch sessions without editing.
    rt.update(|s, tx| {
        s.composer.exit_shell_mode();
        s.draft = TextEdit::new("/undo");
        send(s, tx, false);
    });
    assert!(rt.state.composer.builtin_slash.notice.is_some());
    rt.update(|s, _| {
        let mut other = s.composer.picker.backend().unwrap().clone();
        other.session = "ses_2".into();
        s.composer.picker.bind(other);
    });
    rt.frame(0.02);
    assert!(
        rt.state.composer.builtin_slash.notice.is_none(),
        "switching conversations must clear a synchronous builtin slash error notice"
    );
}

#[test]
fn builtin_undo_prefill_preserves_recall_attachments_and_busy_device() {
    let run_undo = |setup_while_inflight: fn(&mut crate::State, &mut rune::Tx)| {
        let gate = Arc::new(Mutex::new(false));
        let gate_c = Arc::clone(&gate);
        let mock = spawn_mock(4, move |req, _| {
            if req.contains("/api/speech/capabilities") {
                return (404, "{}".into());
            }
            if req.starts_with("GET /workspaces/ws_1/instance/api/session/ses_1 ") {
                let start = Instant::now();
                while !*gate_c.lock().unwrap() && start.elapsed() < Duration::from_secs(3) {
                    thread::sleep(Duration::from_millis(10));
                }
                return (
                    200,
                    json!({"data": {"id": "ses_1", "revert": null}}).to_string(),
                );
            }
            if req.starts_with("POST /workspaces/ws_1/instance/api/session/ses_1/revert/stage ") {
                return (200, json!({"data": {"messageID": "msg_u1"}}).to_string());
            }
            (404, "{}".into())
        });
        let (mut rt, _) = bound_runtime(&mock.base, (1280.0, 800.0));
        rt.update(|s, tx| {
            s.messages.push(
                Message {
                    completed: true,
                    id: "msg_u1".into(),
                    role: "user".into(),
                    body: "Undone prompt".into(),
                    usage: None,
                    parts: vec![],
                }
                .into(),
            );
            s.draft = TextEdit::new("/undo");
            send(s, tx, false);
        });
        assert!(rt.state.composer.builtin_slash.pending());
        rt.update(setup_while_inflight);
        *gate.lock().unwrap() = true;
        wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
        rt.frame(0.02);
        rt
    };

    // 1. Active recall stash: /undo must skip prefill and keep the stashed draft + attachments.
    let rt_recall = run_undo(|s, tx| {
        s.draft = TextEdit::new("stashed draft");
        s.composer
            .draft
            .attach(super::super::draft::Attachment::Path("src/lib.rs".into()));
        assert!(super::super::recall::fixture_record(
            s,
            String::new(),
            true,
            crate::workspace::memory_budget::Limits::DEFAULT,
        ));
        assert!(super::super::recall::step(s, true, true, tx));
        assert!(s.draft.text.is_empty());
        assert!(s.composer.recall.is_some());
    });
    assert_eq!(rt_recall.state.draft.text, "");
    let stashed = rt_recall
        .state
        .composer
        .recall
        .as_ref()
        .expect("recall stash must remain intact when /undo settles");
    assert_eq!(stashed.edit().text, "stashed draft");
    assert_eq!(stashed.draft().attachments.len(), 1);

    // 2. Attached files on empty text: /undo must skip prefill.
    let rt_att = run_undo(|s, _| {
        s.composer
            .draft
            .attach(super::super::draft::Attachment::Path("README.md".into()));
    });
    assert_eq!(rt_att.state.draft.text, "");
    assert_eq!(rt_att.state.composer.draft.attachments.len(), 1);

    // 3. Busy device picker: /undo must skip prefill.
    let rt_busy = run_undo(|s, _| {
        s.composer.device.choosing = true;
    });
    assert_eq!(rt_busy.state.draft.text, "");

    let rt_edited = run_undo(|s, _| s.draft.replace_text("New question"));
    assert_eq!(rt_edited.state.draft.text, "New question");
    assert!(rt_edited.state.composer.builtin_slash.notice.is_none());
}

#[test]
fn builtin_redo_clears_undo_prefill_unless_user_edited() {
    let staged = Arc::new(Mutex::new(false));
    let staged_c = Arc::clone(&staged);
    let mock = spawn_mock(12, move |req, _| {
        if req.contains("/api/speech/capabilities") {
            return (404, "{}".into());
        }
        if req.starts_with("GET /workspaces/ws_1/instance/api/session/ses_1 ") {
            let revert = if *staged_c.lock().unwrap() {
                json!({"messageID": "msg_u1"})
            } else {
                json!(null)
            };
            return (
                200,
                json!({"data": {"id": "ses_1", "revert": revert}}).to_string(),
            );
        }
        if req.starts_with("POST /workspaces/ws_1/instance/api/session/ses_1/revert/stage ") {
            *staged_c.lock().unwrap() = true;
            return (200, json!({"data": {"messageID": "msg_u1"}}).to_string());
        }
        if req.starts_with("DELETE /workspaces/ws_1/instance/api/session/ses_1/revert ") {
            *staged_c.lock().unwrap() = false;
            return (204, String::new());
        }
        (404, "{}".into())
    });

    let (mut rt, _) = bound_runtime(&mock.base, (1280.0, 800.0));
    rt.update(|s, tx| {
        s.messages.push(
            Message {
                completed: true,
                id: "msg_u1".into(),
                role: "user".into(),
                body: "Undone prompt".into(),
                usage: None,
                parts: vec![],
            }
            .into(),
        );
        s.draft = TextEdit::new("/undo");
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    rt.frame(0.02);
    assert_eq!(rt.state.draft.text, "Undone prompt");
    assert!(!rt.state.composer.draft_was_empty.get());

    // Direct /redo clears the untouched undo prefill.
    rt.update(|s, tx| {
        assert!(super::super::slash_builtin::execute(
            s,
            super::super::slash_builtin::BuiltinKind::Redo,
            tx
        ));
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    rt.frame(0.02);
    assert_eq!(rt.state.draft.text, "");
    assert!(rt.state.composer.draft_was_empty.get());

    // After a second /undo, user edits to the prefilled draft must be preserved by /redo.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/undo");
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    rt.frame(0.02);
    assert_eq!(rt.state.draft.text, "Undone prompt");

    rt.update(|s, tx| {
        s.draft.replace_text("Undone prompt with edits");
        super::super::view::changed(s, tx);
        assert!(super::super::slash_builtin::execute(
            s,
            super::super::slash_builtin::BuiltinKind::Redo,
            tx
        ));
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    rt.frame(0.02);
    assert_eq!(rt.state.draft.text, "Undone prompt with edits");
}
