use super::*;
use rune::file_dialog::FileHandle;

const BODY: &str = r#"{"info":{"id":"ses-1","extra":123},"messages":[{"id":"outside-window"}]}"#;

fn runtime(base: &str) -> (Runtime<State>, std::sync::mpsc::Receiver<()>) {
    let mut s = active_session_state(base);
    let (wake, woken) = crate::files::test_http::wake_channel();
    s.wake = wake;
    let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(false, 1.0));
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    rt.poll = Some(|s, _, tx| poll(s, tx));
    settle(&mut rt);
    (rt, woken)
}

fn choose_export(rt: &mut Runtime<State>) {
    send_key(rt, Key::Command('p'), primary_mods(true));
    rt.paste("Export conversation");
    settle(rt);
    send_key(rt, Key::Enter, Mods::default());
    assert!(rt.find("session-export-dialog").is_some());
}

fn wait_for_picker(rt: &mut Runtime<State>, woken: &std::sync::mpsc::Receiver<()>) {
    click(rt, "session-export-confirm");
    crate::files::test_http::wait_woken(woken, Duration::from_secs(3), "export picker", || {
        rt.frame(1.0 / 60.0);
        rt.file_dialog().is_some()
    });
}

#[test]
fn export_saves_the_transfer_unchanged_and_plaintext_requires_a_fresh_choice() {
    let (base, seen, _server) = mock_router(|_| ("200 OK", BODY.into()), 2);
    let (mut rt, woken) = runtime(&base);
    let file = FileHandle::from_bytes("chosen.json", Vec::new());
    for sanitize in [false, true] {
        choose_export(&mut rt);
        if !sanitize {
            click(&mut rt, "session-export-redact");
        }
        wait_for_picker(&mut rt, &woken);
        assert!(seen.lock().unwrap().last().unwrap().starts_with(&format!(
            "GET /api/workspaces/header-windows/sessions/ses-1/export?sanitize={sanitize} HTTP/"
        )));
        if sanitize {
            rt.resolve_file_dialog_handle(Some(file.clone())).unwrap();
            wait_frame(&mut rt, &woken, "export write", |s| !is_open(s));
            assert_eq!(file.read_bytes().unwrap(), BODY.as_bytes());
        } else {
            rt.resolve_file_dialog_handle(None).unwrap();
            settle(&mut rt);
            assert!(!is_open(&rt.state));
            assert!(file.read_bytes().unwrap().is_empty());
        }
    }
}

#[test]
fn rejected_redacted_export_stays_in_the_dialog_without_plaintext_fallback() {
    let (base, seen, _server) = mock_router(|_| ("502 Bad Gateway", "{}".into()), 1);
    let (mut rt, woken) = runtime(&base);
    choose_export(&mut rt);
    assert!(seen.lock().unwrap().is_empty());
    click(&mut rt, "session-export-confirm");
    crate::files::test_http::wait_woken(&woken, Duration::from_secs(3), "export failure", || {
        rt.frame(1.0 / 60.0);
        rt.find("session-export-error").is_some()
    });
    assert!(rt.file_dialog().is_none());
    assert!(seen.lock().unwrap()[0].contains("sanitize=true"));
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(!is_open(&rt.state));
}

#[test]
fn an_answer_from_a_previous_conversation_cannot_write_the_export() {
    let (base, _, _server) = mock_router(|_| ("200 OK", BODY.into()), 1);
    let (mut rt, woken) = runtime(&base);
    choose_export(&mut rt);
    wait_for_picker(&mut rt, &woken);
    let file = FileHandle::from_bytes("stale.json", b"existing".to_vec());
    rt.update(|s, _| s.renew_scope());
    rt.resolve_file_dialog_handle(Some(file.clone())).unwrap();
    settle(&mut rt);
    assert!(!is_open(&rt.state));
    assert_eq!(file.read_bytes().unwrap(), b"existing");
}
