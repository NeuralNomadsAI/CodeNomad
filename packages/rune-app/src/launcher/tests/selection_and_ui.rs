use super::super::{
    sessions::{bind, can_rebind},
    *,
};
use crate::Phase;

#[test]
fn pending_selection_cannot_consume_the_departing_draft() {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let (out, commands) = bounded(1);
    state.commands = Some(out);
    state.draft = TextEdit::new("keep this draft");
    state.screen.launcher_mut().unwrap().pending = true;
    let mut rt = rune::Runtime::new(
        state,
        crate::view,
        (1000.0, 800.0),
        rune::Env::new(false, 1.0),
    );
    rt.update(crate::send);
    assert!(commands.try_recv().is_err());
    assert_eq!(rt.state.draft.text, "keep this draft");
    rt.update(|s, tx| {
        s.screen.launcher_mut().unwrap().listing = true;
        crate::send(s, tx);
    });
    let prompt_id = match commands.try_recv() {
        Ok(crate::transport::Command::Prompt(prompt)) if prompt.text == "keep this draft" => {
            prompt.id
        }
        other => panic!("expected prompt, got {other:?}"),
    };
    rt.update(|s, _| s.phase = Phase::Streaming);
    assert!(
        can_change_session(&rt.state),
        "unacknowledged in-flight prompt POST must not block session switching"
    );
    if let Some(id) = prompt_id {
        rt.update(|s, _| {
            crate::composer::acknowledge(
                s,
                &id,
                crate::transport::PromptOutcome::Confirmed(id.clone()),
            );
        });
    }
    assert!(
        can_change_session(&rt.state),
        "once the prompt is acknowledged, Phase::Streaming must keep session switching enabled"
    );
}

#[test]
fn a_new_navigation_intent_invalidates_an_admitted_notification_selection() {
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    s.phase = Phase::Ready;
    let (out, input) = bounded(1);
    let ticket = s.notifications.navigation_ticket();
    let launcher = s.screen.launcher_mut().unwrap();
    launcher.result = Some(input);
    let occurrence = launcher.fixture_selection_occurrence(ticket);
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    assert!(
        out.try_send(Ok(Reply::Selected(
            occurrence,
            vec![],
            Some((backend, "Stale".into(), None, Instant::now(), "root".into())),
            None,
        )))
        .is_ok()
    );
    s.notifications.supersede_navigation();
    let mut runtime =
        rune::Runtime::new(s, crate::view, (1000.0, 800.0), rune::Env::new(false, 1.0));
    runtime.update(|s, tx| {
        assert!(poll(s, tx));
        assert_eq!(s.chat_title, "Fixture conversation");
        assert!(!s.screen.launcher().unwrap().pending);
    });
}

#[test]
fn a_selection_reply_replaces_a_session_that_resumed_streaming() {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let project = state.screen.launcher().unwrap().project.clone().unwrap();
    let current = Backend {
        client: codenomad_client::http::Http::new().unwrap(),
        base: "http://127.0.0.1:9/".into(),
        workspace: project.id.clone(),
        session: "current".into(),
        client_id: "fixture".into(),
        session_directory: None,
        fresh_mode: false,
    };
    state.workspace = Some(crate::workspace::Ui::new());
    crate::workspace::connected(&mut state);
    crate::workspace::opened(&mut state, &project);
    crate::workspace::bound(&mut state, &current);
    state.draft = TextEdit::new("unsent streaming draft");
    let (out, input) = bounded(1);
    let ticket = state.notifications.navigation_ticket();
    let launcher = state.screen.launcher_mut().unwrap();
    launcher.result = Some(input);
    let occurrence = launcher.fixture_selection_occurrence(ticket);
    let (events, incoming) = bounded(1);
    state.incoming = Some(incoming);
    assert!(
        events
            .try_send(crate::transport::Event::Sync(crate::history::Page {
                rows: vec![],
                older: None,
                newer: None,
                running: true,
                user_file_references: false,
            }))
            .is_ok()
    );
    let backend = Backend {
        client: codenomad_client::http::Http::new().unwrap(),
        base: "http://127.0.0.1:9/".into(),
        workspace: project.id.clone(),
        session: "another".into(),
        client_id: "fixture".into(),
        session_directory: None,
        fresh_mode: false,
    };
    assert!(
        out.try_send(Ok(Reply::Selected(
            occurrence,
            vec![],
            Some((
                backend,
                "Another".into(),
                None,
                Instant::now(),
                "root".into()
            )),
            None,
        )))
        .is_ok()
    );
    let mut rt = rune::Runtime::new(
        state,
        crate::view,
        (1000.0, 800.0),
        rune::Env::new(false, 1.0),
    );
    rt.update(|s, tx| {
        crate::poll(s, 0.0, tx);
    });
    assert!(
        rt.state.phase == Phase::Loading,
        "switching away from a streaming session must reset phase to Loading instead of leaking Streaming"
    );
    assert_eq!(rt.state.chat_title, "Another");
    assert_eq!(crate::workspace::active_session(&rt.state), Some("another"));
    assert!(!rt.state.screen.launcher().unwrap().pending);
    assert!(rt.state.draft.text.is_empty());
    // Binding back to the streaming session must restore its preserved draft.
    let restored = crate::workspace::bound(&mut rt.state, &current);
    assert_eq!(restored, "unsent streaming draft");
}

#[test]
fn a_rebind_of_the_current_session_keeps_the_last_history_until_sync() {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let backend = Backend {
        client: codenomad_client::http::Http::new().unwrap(),
        base: "http://127.0.0.1:9/".into(),
        workspace: "header-windows".into(),
        session: "session".into(),
        client_id: "fixture".into(),
        session_directory: None,
        fresh_mode: false,
    };
    let launcher = state.screen.launcher_mut().unwrap();
    let project = launcher.project.clone().unwrap();
    launcher.connection = Some(backend.clone());
    state.workspace = Some(crate::workspace::Ui::new());
    crate::workspace::opened(&mut state, &project);
    crate::workspace::bound(&mut state, &backend);
    state.draft = TextEdit::new("held draft");
    let mut agent = crate::agent::Ui::new(crate::agent::start(backend.clone(), state.wake.clone()));
    agent
        .reasons
        .insert("pending".into(), TextEdit::new("unsent answer"));
    agent.busy = true;
    state.agent = Some(agent);
    state.phase = Phase::Failed;
    assert!(can_rebind(&state, "session") && crate::agent::navigation_blocked(&state));
    let mut rt = rune::Runtime::new(
        state,
        crate::view,
        (1100.0, 800.0),
        rune::Env::new(false, 1.0),
    );
    rt.update(move |s, tx| bind(s, backend, "Fixture conversation".into(), None, "root", tx));
    assert_eq!(rt.state.draft.text, "held draft");
    assert_eq!(rt.state.messages.len(), 1);
    assert_eq!(rt.state.messages[0].body, "Fixture message");
    assert!(rt.state.phase == Phase::Loading);
    assert_eq!(
        rt.state.agent.as_ref().unwrap().reasons["pending"].text,
        "unsent answer"
    );
    assert!(rt.state.agent.as_ref().unwrap().busy);
}

#[test]
fn session_choices_remain_visible_in_the_scrolling_launcher() {
    for viewport in [(320.0, 640.0), (1400.0, 1600.0)] {
        let mut state = crate::init();
        let mut launcher = Launcher::with_boot(std::sync::Arc::new(|| {}), None);
        launcher.connection = Some(Backend {
            client: codenomad_client::http::Http::new().unwrap(),
            base: "http://127.0.0.1:9/".into(),
            workspace: String::new(),
            session: String::new(),
            client_id: "fixture".into(),
            session_directory: None,
            fresh_mode: false,
        });
        launcher.project = Some(Project {
            id: "project".into(),
            path: "/fixture".into(),
            temporary: false,
        });
        launcher.sessions = vec![Session {
            id: "existing".into(),
            title: "Existing history".into(),
        }];
        state.screen = crate::Screen::Launcher(Box::new(launcher));
        let mut runtime =
            rune::Runtime::new(state, crate::view, viewport, rune::Env::new(false, 1.0));
        for _ in 0..8 {
            runtime.frame(1.0 / 60.0);
        }
        if viewport.0 < 610.0 {
            let (x, y) = runtime.find("sessions-panel-toggle").unwrap();
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
        }
        runtime.update(|_, tx| {
            tx.scroll_into_view("session-existing");
            tx.instant();
        });
        for _ in 0..12 {
            runtime.frame(1.0 / 60.0);
        }
        let choice = runtime
            .elements()
            .into_iter()
            .find(|e| e.path.ends_with("/session-existing"))
            .unwrap();
        let [_, y, _, height] = choice.rect;
        assert!(
            height > 0.0 && y < viewport.1 && y + height > 0.0,
            "session choice must have visible geometry: {:?}",
            choice.rect
        );
        let (x, y) = runtime.find("session-existing").unwrap();
        assert!(x >= 0.0 && x < viewport.0 && y >= 0.0 && y < viewport.1);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn slow_local_server_shows_the_loading_home_then_its_theme() {
    use std::{
        io::{Read, Write},
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        },
        time::{Duration, Instant},
    };

    // Answers the listing at once and holds the two appearance reads until released.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let (stop, release) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let reads = Arc::new(AtomicUsize::new(0));
    let (stopped, released, held_reads) = (stop.clone(), release.clone(), reads.clone());
    let server = std::thread::spawn(move || {
        let reply = |mut socket: std::net::TcpStream, status: &str, body: &str| {
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(response.as_bytes());
        };
        let mut held = Vec::new();
        while !stopped.load(SeqCst) {
            if let Ok((mut socket, _)) = listener.accept() {
                let _ = socket.set_nonblocking(false);
                let _ = socket.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buffer = [0; 2048];
                let read = socket.read(&mut buffer).unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]);
                if request.starts_with("GET /api/meta ") {
                    let body = r#"{"apiContract":1,"serverId":"srv-slow","capabilities":[]}"#;
                    reply(socket, "200 OK", body);
                } else if request.starts_with("GET /api/workspaces ") {
                    reply(socket, "200 OK", "[]");
                } else if request.starts_with("GET /api/storage/config/ui") {
                    held.push((socket, r#"{"settings":{"highContrast":"on"}}"#));
                    held_reads.fetch_add(1, SeqCst);
                } else if request.starts_with("GET /api/storage/state/ui") {
                    held.push((socket, r#"{"appearancePreferences":{"mode":"dark"}}"#));
                    held_reads.fetch_add(1, SeqCst);
                } else {
                    reply(socket, "404 Not Found", "");
                }
            }
            if released.load(SeqCst) {
                for (socket, body) in held.drain(..) {
                    reply(socket, "200 OK", body);
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    });

    let (boot, input) = bounded(1);
    let mut state = crate::init();
    state.screen =
        crate::Screen::Launcher(Box::new(Launcher::with_boot(Arc::new(|| {}), Some(input))));
    let mut runtime = rune::Runtime::new(
        state,
        crate::view,
        (640.0, 800.0),
        rune::Env::new(false, 1.0),
    );
    runtime.poll = Some(crate::poll);
    runtime.frame(0.0);
    // Blank at first, so that a server that answers at once shows the home in its theme only.
    assert!(runtime.find("preferences-bootstrap").is_some());
    runtime.frame(2.0);
    assert!(runtime.find("preferences-bootstrap").is_none());
    let tree = runtime.accessibility_json().to_string();
    assert!(tree.contains(crate::strings::t("rune.loading")));

    boot.try_send(Ok(own_server(base))).unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        runtime.frame(0.05);
        assert!(runtime.find("preferences-bootstrap").is_none());
        if reads.load(SeqCst) >= 2 {
            release.store(true, SeqCst);
        }
        let themed = {
            let prefs = runtime.state.settings.shared.borrow();
            prefs.mode() == "dark" && prefs.contrast() == "on"
        };
        if themed {
            break;
        }
        assert!(Instant::now() < deadline, "the appearance was not applied");
        std::thread::sleep(Duration::from_millis(5));
    }
    // Once read, the limit is over: another server's appearance is awaited blank again.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut other = own_server(format!("http://{}/", silent.local_addr().unwrap())).0;
    other.client_id = "other".into();
    runtime.update(|s, _| s.screen.launcher_mut().unwrap().connection = Some(other));
    runtime.frame(0.1);
    runtime.frame(2.0);
    assert!(runtime.find("preferences-bootstrap").is_some());
    stop.store(true, SeqCst);
    server.join().unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
fn own_server(base: String) -> (Backend, crate::platform::LocalHost) {
    let backend = Backend {
        client: codenomad_client::http::Http::new().unwrap(),
        base,
        workspace: String::new(),
        session: String::new(),
        client_id: "fixture".into(),
        session_directory: None,
        fresh_mode: false,
    };
    let host = crate::platform::LocalHost::fixture(|| crate::platform::ManagedRenewal::Denied);
    (backend, host)
}

// The address arrives at once, then nothing is answered. The blank ends on its own timer, and a
// tab restored before the appearance arrives does not blank the window again.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn local_server_frozen_after_its_address_leaves_the_window_drawn() {
    // Never accepts: every request hangs.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/", silent.local_addr().unwrap());
    let (boot, input) = bounded(1);
    boot.try_send(Ok(own_server(base))).unwrap();
    let mut state = crate::init();
    state.screen = crate::Screen::Launcher(Box::new(Launcher::with_boot(
        std::sync::Arc::new(|| {}),
        Some(input),
    )));
    let mut runtime = rune::Runtime::new(
        state,
        crate::view,
        (640.0, 800.0),
        rune::Env::new(false, 1.0),
    );
    runtime.poll = Some(crate::poll);
    runtime.frame(0.0);
    assert!(!runtime.state.screen.launcher().unwrap().booting());
    runtime.frame(0.99);
    assert!(runtime.find("preferences-bootstrap").is_some());
    let due = runtime.wake_deadline().expect("the blank ends by itself");
    assert!((due - 1.0).abs() < 1e-3, "{due}");
    runtime.frame(due - runtime.clock + 1e-6);
    assert!(runtime.find("preferences-bootstrap").is_none());

    runtime.update(|s, _| {
        let chat = crate::Screen::Chat { launcher: None };
        if let crate::Screen::Launcher(launcher) = std::mem::replace(&mut s.screen, chat) {
            s.screen = crate::Screen::Chat {
                launcher: Some(launcher),
            };
        }
    });
    runtime.frame(0.1);
    assert!(runtime.find("preferences-bootstrap").is_none());
}

#[cfg(not(target_arch = "wasm32"))]
fn starting(
    boot: codenomad_client::Receiver<crate::history::Result<(Backend, crate::platform::LocalHost)>>,
) -> rune::Runtime<crate::State> {
    let mut state = crate::init();
    state.screen = crate::Screen::Launcher(Box::new(Launcher::with_boot(
        std::sync::Arc::new(|| {}),
        Some(boot),
    )));
    let mut runtime = rune::Runtime::new(
        state,
        crate::view,
        (640.0, 800.0),
        rune::Env::new(false, 1.0),
    );
    runtime.poll = Some(crate::poll);
    runtime.frame(0.0);
    runtime
}

// Connects the launcher to a server that answers nothing and has no local host.
#[cfg(not(target_arch = "wasm32"))]
fn assert_another_server_is_awaited_blank(runtime: &mut rune::Runtime<crate::State>) {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut other = own_server(format!("http://{}/", silent.local_addr().unwrap())).0;
    other.client_id = "other".into();
    runtime.update(|s, _| {
        let launcher = s.screen.launcher_mut().unwrap();
        launcher.host = None;
        launcher.connection = Some(other);
    });
    runtime.frame(0.1);
    runtime.frame(2.0);
    assert!(runtime.find("preferences-bootstrap").is_some());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_local_server_that_fails_before_the_limit_leaves_none_behind() {
    let (boot, input) = bounded(1);
    let mut runtime = starting(input);
    boot.try_send(Err("no server".into())).unwrap();
    runtime.frame(0.2);
    assert!(
        runtime
            .wake_deadline()
            .is_none_or(|due| (due - 1.0).abs() > 1e-3)
    );
    assert_another_server_is_awaited_blank(&mut runtime);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_failed_appearance_read_before_the_limit_leaves_none_behind() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut socket in listener.incoming().flatten() {
            let mut buffer = [0; 2048];
            let read = socket.read(&mut buffer).unwrap_or(0);
            let request = &buffer[..read];
            // The preferences are read once the server is attested.
            let (status, body) = if request.starts_with(b"GET /api/meta ") {
                (
                    "200 OK",
                    r#"{"apiContract":1,"serverId":"srv","capabilities":[]}"#,
                )
            } else if request.starts_with(b"GET /api/workspaces ") {
                ("200 OK", "[]")
            } else if request.starts_with(b"GET /api/storage/config/ui") {
                ("200 OK", "{}")
            } else {
                ("500 Internal Server Error", "{}")
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(response.as_bytes());
        }
    });
    let (boot, input) = bounded(1);
    boot.try_send(Ok(own_server(base))).unwrap();
    let mut runtime = starting(input);
    for _ in 0..500 {
        if runtime.find("preferences-bootstrap").is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        runtime.frame(0.001);
    }
    assert!(runtime.find("preferences-bootstrap").is_none());
    assert!(runtime.clock < 1.0);
    assert!(
        runtime
            .wake_deadline()
            .is_none_or(|due| (due - 1.0).abs() > 1e-3)
    );
    assert_another_server_is_awaited_blank(&mut runtime);
}

// Web, Android and another server's sign-in: more than a second is ordinary there.
#[test]
fn a_wait_other_than_the_local_server_keeps_the_window_blank() {
    let mut launcher = Launcher::with_boot(std::sync::Arc::new(|| {}), None);
    launcher.pending = true;
    let mut state = crate::init();
    state.screen = crate::Screen::Launcher(Box::new(launcher));
    let mut runtime = rune::Runtime::new(
        state,
        crate::view,
        (640.0, 800.0),
        rune::Env::new(false, 1.0),
    );
    runtime.poll = Some(crate::poll);
    runtime.frame(0.0);
    runtime.frame(2.0);
    assert!(runtime.find("preferences-bootstrap").is_some());
}

#[test]
fn bootstrap_failure_reaches_the_rendered_launcher() {
    let (out, input) = bounded(1);
    let mut state = crate::init();
    state.screen = crate::Screen::Launcher(Box::new(Launcher::with_boot(
        std::sync::Arc::new(|| {}),
        Some(input),
    )));
    out.try_send(Err("private backend startup detail".into()))
        .unwrap();
    let mut runtime = rune::Runtime::new(
        state,
        crate::view,
        (640.0, 800.0),
        rune::Env::new(false, 1.0),
    );
    runtime.poll = Some(crate::poll);
    runtime.frame(0.0);
    assert_eq!(
        runtime.state.screen.launcher().unwrap().error,
        Some("rune.local_server_error")
    );
    let tree = runtime.accessibility_json().to_string();
    assert!(tree.contains(crate::strings::t("rune.local_server_error")));
    assert!(!tree.contains("private backend startup detail"));
    assert!(runtime.find("launcher-server-retry").is_some());
}

#[test]
fn shared_fields_edit_their_inner_models_and_stale_launcher_input_is_discarded() {
    let mut state = crate::init();
    let mut launcher = Launcher::fixture();
    launcher.address = TextEdit::new("");
    launcher.password = TextEdit::new("");
    state.screen = crate::Screen::Launcher(Box::new(launcher));
    let mut rt = rune::Runtime::new(
        state,
        crate::view,
        (640.0, 800.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    for (key, value) in [
        ("server-address", "synthetic-server"),
        ("server-password", "synthetic-password"),
    ] {
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.paste(value);
        rt.frame(0.02);
    }
    assert_eq!(
        rt.state.screen.launcher().unwrap().address.text,
        "synthetic-server"
    );
    assert_eq!(
        rt.state.screen.launcher().unwrap().password.text,
        "synthetic-password"
    );
    rt.state.show_chat();
    rt.state.draft = TextEdit::new("current composer");
    rt.paste("late password edit");
    rt.frame(0.02);
    assert_eq!(
        rt.state.screen.launcher().unwrap().password.text,
        "synthetic-password"
    );
    assert_eq!(rt.state.draft.text, "current composer");
}

#[test]
fn failed_session_retry_stays_reconnecting_until_sync_and_reverts_on_error() {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let backend = Backend {
        client: codenomad_client::http::Http::new().unwrap(),
        base: "http://127.0.0.1:9/".into(),
        workspace: "header-windows".into(),
        session: "session".into(),
        client_id: "fixture".into(),
        session_directory: Some("/project".into()),
        fresh_mode: false,
    };
    let project = {
        let launcher = state.screen.launcher_mut().unwrap();
        launcher.connection = Some(backend.clone());
        launcher.project.clone().unwrap()
    };
    state.workspace = Some(crate::workspace::Ui::new());
    crate::workspace::connected(&mut state);
    crate::workspace::opened(&mut state, &project);
    crate::workspace::bound(&mut state, &backend);
    state.draft = TextEdit::new("Draft across device revocation");
    state.phase = Phase::Failed;
    state.commands = None;
    let mut rt = rune::Runtime::new(
        state,
        crate::view,
        (1100.0, 800.0),
        rune::Env::new(false, 1.0),
    );

    // Retrying a failed session with no live transport enters Phase::Reconnecting immediately.
    rt.update(crate::retry_connection);
    assert!(rt.state.screen.launcher().unwrap().pending);
    assert!(rt.state.phase == Phase::Reconnecting);
    assert!(rt.state.incoming.is_none());

    // If the rebind lookup fails, phase reverts to Phase::Failed so Retry stays actionable.
    let (err_out, err_in) = bounded(1);
    rt.state.screen.launcher_mut().unwrap().result = Some(err_in);
    assert!(
        err_out
            .try_send(Err("sessionList.reload.error".into()))
            .is_ok()
    );
    rt.update(|s, tx| {
        assert!(poll(s, tx));
    });
    assert!(!rt.state.screen.launcher().unwrap().pending);
    assert!(rt.state.phase == Phase::Failed);

    // A succeeding retry keeps Phase::Reconnecting through Reply::Selected -> bind_at until sync.
    rt.update(crate::retry_connection);
    assert!(rt.state.phase == Phase::Reconnecting);
    rt.state
        .screen
        .launcher_mut()
        .unwrap()
        .send_selected_for_test(backend, "Fixture conversation");
    rt.update(|s, tx| {
        assert!(poll(s, tx));
    });
    assert!(rt.state.phase == Phase::Reconnecting);
    assert!(rt.state.commands.is_some());
    assert!(rt.state.incoming.is_some());
    assert_eq!(rt.state.draft.text, "Draft across device revocation");
}
