use super::{
    Backend, Key, KeyEvent, Mods, primary_mods, project_runtime, send_key, settings, settle,
    workspace, workspace_state,
};
use crate::Phase;

#[test]
fn m4_active_catalog_shortcuts_are_wired() {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let captured = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_srv = captured.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let server = std::thread::spawn(move || {
        while !stop_srv.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]);
            let first = head.lines().next().unwrap_or("");
            let payload = if first.starts_with("GET /api/meta ") {
                r#"{"serverId":"srv-m4","apiContract":1,"capabilities":["opencode-admin"]}"#
            } else {
                if !first.is_empty() {
                    captured_srv.lock().unwrap().push(first.to_owned());
                }
                r#"{"ok":true}"#
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let mut s = workspace_state(1);
    let backend = Backend {
        workspace: "ws-m4".into(),
        session: "session-1".into(),
        ..Backend::unauthenticated(&format!("http://{addr}/")).unwrap()
    };
    workspace::bound(&mut s, &backend);
    crate::chat::test_bind_children(&mut s, backend);
    let (handle, stop_rx) = crate::agent::Handle::test_with_stop();
    let mut agent = crate::agent::Ui::new(handle);
    agent.known = true;
    agent.online = true;
    s.agent = Some(agent);
    s.phase = Phase::Ready;

    let mut rt = project_runtime(s);

    // Move focus away from the composer, then Mod+P focuses the composer.
    rt.update(|_, tx| tx.focus("sessions-panel-toggle", true));
    settle(&mut rt);
    assert!(!rt.state.draft.focused);
    send_key(&mut rt, Key::Command('p'), primary_mods(false));
    assert!(
        rt.state.draft.focused,
        "Mod+P (focus-input) must focus the composer"
    );

    // Escape blurs the composer when idle.
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(
        !rt.state.draft.focused,
        "Escape (prompt-blur) must blur the composer when idle"
    );

    // Mod+B does nothing when idle, and triggers background when streaming/busy.
    send_key(&mut rt, Key::Command('b'), primary_mods(false));
    assert!(
        captured.lock().unwrap().is_empty(),
        "Mod+B must be a no-op while idle"
    );

    rt.state.phase = Phase::Streaming;
    if let Some(agent) = rt.state.agent.as_mut() {
        agent.running = true;
    }
    send_key(&mut rt, Key::Command('b'), primary_mods(false));
    let mut background_seen = false;
    for _ in 0..50 {
        if !captured.lock().unwrap().is_empty() {
            background_seen = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        background_seen
            && captured.lock().unwrap()[0]
                .starts_with("POST /workspaces/ws-m4/instance/api/session/session-1/background "),
        "Mod+B (session-background) must dispatch background HTTP request, got {:?}",
        *captured.lock().unwrap()
    );

    // Escape x2 aborts an active session on the second press within 1000ms (ignoring key repeat).
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(
        rt.state.composer.escape_abort_at.is_some(),
        "first Escape must arm session-abort debounce"
    );
    assert!(
        stop_rx.try_recv().is_err(),
        "first Escape must not abort immediately"
    );
    rt.repeat_key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(
        stop_rx.try_recv().is_err(),
        "key repeat on Escape must not trigger session-abort"
    );
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(
        stop_rx.try_recv().is_ok(),
        "second Escape within 1000ms must trigger agent.stop()"
    );
    assert!(rt.state.composer.escape_abort_at.is_none());

    // Returning to idle clears an armed single-Escape debounce without waiting for another keypress.
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.composer.escape_abort_at.is_some());
    rt.state.phase = Phase::Ready;
    if let Some(agent) = rt.state.agent.as_mut() {
        agent.running = false;
    }
    rt.update(|s, tx| {
        let _ = crate::composer::poll_draft_check(s, tx);
    });
    assert!(
        rt.state.composer.escape_abort_at.is_none(),
        "transition to idle must clear armed escape_abort_at"
    );

    // Mod+Shift+L (switch-to-info) honors opencode-admin capability and opens OpenCode settings.
    assert!(!settings::has_window(&rt.state));
    send_key(&mut rt, Key::Command('l'), primary_mods(true));
    assert!(
        !settings::has_window(&rt.state),
        "Mod+Shift+L must not open OpenCode settings without opencode-admin connection"
    );
    let conn = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    let attest = conn.clone();
    let (done_tx, done_rx) = std::sync::mpsc::sync_channel(1);
    crate::platform::spawn(async move {
        let _ = done_tx.try_send(attest.attest_server().await.is_ok());
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        if let Ok(ok) = done_rx.try_recv() {
            assert!(ok, "test server attestation must succeed");
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for test server attestation"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if let Some(l) = rt.state.screen.launcher_mut() {
        l.connection = Some(conn);
    }
    send_key(&mut rt, Key::Command('l'), primary_mods(true));
    assert!(
        settings::has_window(&rt.state),
        "Mod+Shift+L (switch-to-info) must open Preferences on OpenCode when opencode-admin is supported"
    );

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = server.join();
}
