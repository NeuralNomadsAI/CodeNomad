use super::super::{
    actions::apply_deleted_session, delete_disabled, fixture_favorites, is_favorite, is_open, poll,
    request_delete, toggle_favorite,
};
use super::{state_with_sessions, under_way};
use crate::{backend::Backend, launcher, strings, workspace};
use rune::{Env, Runtime};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

#[test]
fn unauthorized_401_triggers_auth_recovery_and_active_delete_falls_back_to_neighbor() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = format!("http://{}/", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0u8; 2048];
                    let _ = stream.read(&mut buf);
                    let body = br#"{"error":"Unauthorized"}"#;
                    let resp = format!(
                        "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(body);
                    return;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(_) => return,
            }
        }
    });

    let s = state_with_sessions(&addr);
    let mut rt = Runtime::new(
        s,
        |s, cx| strings::with_locale("en", || crate::view(s, cx)),
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.update(|s, _| {
        fixture_favorites(s, &[]);
    });
    rt.frame(1.0 / 60.0);

    // Trigger a favorite write that hits 401 -> marks authentication_required.
    rt.update(|s, tx| toggle_favorite(s, "first".into(), tx));
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        rt.update(|s, tx| {
            let _ = poll(s, tx);
        });
        rt.frame(1.0 / 60.0);
        if rt
            .state
            .screen
            .launcher()
            .is_some_and(|l| l.authentication_required)
            || crate::chat::authentication::open(&rt.state)
        {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    worker.join().unwrap();
    assert!(
        rt.state
            .screen
            .launcher()
            .is_some_and(|l| l.authentication_required)
            || crate::chat::authentication::open(&rt.state),
        "HTTP 401 on session action must trigger auth recovery"
    );

    // Serve bind_session_placed for surviving neighbor "second".
    let bind_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    bind_listener.set_nonblocking(true).unwrap();
    let bind_addr = format!("http://{}/", bind_listener.local_addr().unwrap());
    let stop_bind = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_bind_srv = stop_bind.clone();
    let bind_worker = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !stop_bind_srv.load(std::sync::atomic::Ordering::Relaxed) && Instant::now() < deadline
        {
            match bind_listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let line = req.lines().next().unwrap_or("");
                    let payload = if line.contains("/instance/api/session/second") {
                        br#"{"data":{"id":"second","title":"Second","location":{"directory":"/repo"},"listWorktreeSlug":"root"}}"#.to_vec()
                    } else {
                        br#"{"data":[]}"#.to_vec()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(&payload);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(_) => break,
            }
        }
    });

    // 1. Active-session deletion in normal state switches active session to surviving neighbor "second".
    let mut s2 = state_with_sessions(&bind_addr);
    let pid = s2
        .screen
        .launcher()
        .unwrap()
        .project
        .as_ref()
        .unwrap()
        .id
        .clone();
    let backend2 = Backend {
        workspace: pid.clone(),
        session: "first".into(),
        ..Backend::unauthenticated(&bind_addr).unwrap()
    };
    let _ = workspace::bound(&mut s2, &backend2);
    let mut rt2 = Runtime::new(
        s2,
        |s, cx| strings::with_locale("en", || crate::view(s, cx)),
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    rt2.update(|s, tx| {
        fixture_favorites(s, &["first"]);
        apply_deleted_session(s, &backend2, &backend2.workspace, "first", Vec::new(), tx);
    });
    let bind_deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < bind_deadline {
        rt2.update(|s, tx| {
            let _ = launcher::poll(s, tx);
            let _ = poll(s, tx);
        });
        rt2.frame(1.0 / 60.0);
        if workspace::active_session(&rt2.state) == Some("second") {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        rt2.state
            .screen
            .launcher()
            .is_some_and(|l| l.sessions.iter().all(|r| r.id != "first"))
    );
    assert!(!is_favorite(&rt2.state, "first"));
    assert_eq!(
        workspace::active_session(&rt2.state),
        Some("second"),
        "deleting the active session must switch active_session to the surviving neighbor"
    );

    // 2. While streaming, deleting the active session is disabled (non-active remains enabled),
    //    and if an in-flight delete completes during streaming it detaches and switches to "second".
    let mut s3 = state_with_sessions(&bind_addr);
    let backend3 = Backend {
        workspace: pid,
        session: "first".into(),
        ..Backend::unauthenticated(&bind_addr).unwrap()
    };
    let _ = workspace::bound(&mut s3, &backend3);
    s3.phase = crate::Phase::Streaming;
    let mut rt3 = Runtime::new(
        s3,
        |s, cx| strings::with_locale("en", || crate::view(s, cx)),
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    assert!(
        delete_disabled(&rt3.state, "first"),
        "active streaming session must disable Delete"
    );
    assert!(
        !delete_disabled(&rt3.state, "second"),
        "non-active session remains deletable while another session streams"
    );
    rt3.update(|s, tx| {
        request_delete(s, "first".into(), "First".into(), None, tx);
    });
    assert!(
        !is_open(&rt3.state),
        "request_delete must refuse to open for a streaming active session"
    );
    // Simulate an already in-flight DELETE completing while streaming: must detach and move to "second".
    rt3.update(|s, tx| {
        apply_deleted_session(s, &backend3, &backend3.workspace, "first", Vec::new(), tx);
    });
    let stream_deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < stream_deadline {
        rt3.update(|s, tx| {
            let _ = launcher::poll(s, tx);
            let _ = poll(s, tx);
        });
        rt3.frame(1.0 / 60.0);
        if workspace::active_session(&rt3.state) == Some("second") {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    stop_bind.store(true, std::sync::atomic::Ordering::Relaxed);
    bind_worker.join().unwrap();
    assert_eq!(
        workspace::active_session(&rt3.state),
        Some("second"),
        "in-flight active-session deletion during streaming must detach and switch to neighbor"
    );
}

#[test]
fn debug_shell_confirmed_delete_recovers_draft_without_sse() {
    let mut s = state_with_sessions("http://127.0.0.1:9/");
    let l = s.screen.launcher_mut().unwrap();
    l.sessions.truncate(1);
    let mut backend = l.connection.clone().unwrap();
    backend.workspace = l.project.as_ref().unwrap().id.clone();
    backend.session = "first".into();
    workspace::bound(&mut s, &backend);
    fixture_favorites(&mut s, &[]);
    s.draft = rune::TextEdit::new("unsent first");
    let mut tx = rune::Tx::default();
    let (out, rx) = codenomad_client::bounded(1);
    under_way(&mut s, "first", false, &backend, rx);
    assert!(out.try_send(super::super::DeleteOutcome::Deleted).is_ok());
    poll(&mut s, &mut tx);
    assert_eq!(workspace::active_session(&s), None);
    workspace::sync_no_session_draft(&mut s);
    assert_eq!(s.draft.text, "unsent first");
}

#[test]
fn shown_conversation_deleted_elsewhere_is_left_and_keeps_its_draft() {
    let mut s = state_with_sessions("http://127.0.0.1:9/");
    let l = s.screen.launcher_mut().unwrap();
    l.sessions.truncate(1);
    let mut backend = l.connection.clone().unwrap();
    backend.workspace = l.project.as_ref().unwrap().id.clone();
    backend.session = "first".into();
    workspace::bound(&mut s, &backend);
    s.screen.show_chat();
    fixture_favorites(&mut s, &[]);
    s.draft = rune::TextEdit::new("unsent first");
    let mut tx = rune::Tx::default();
    let (events, incoming) = codenomad_client::bounded(1);
    s.incoming = Some(incoming);
    events
        .try_send(crate::transport::Event::SessionDeleted)
        .unwrap();
    crate::chat::events::poll_chat(&mut s, 8);
    poll(&mut s, &mut tx);
    assert_eq!(workspace::active_session(&s), None);
    assert!(s.screen.launcher().is_some_and(|l| l.sessions.is_empty()));
    workspace::sync_no_session_draft(&mut s);
    assert_eq!(s.draft.text, "unsent first");
}

#[test]
fn deleting_parent_with_active_subsession_detaches_forgets_visits_and_skips_deleting_neighbors() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}/", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let worker = thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let line = req.lines().next().unwrap_or("");
                    let payload = if line.contains("/instance/api/session/ses_survivor") {
                        br#"{"data":{"id":"ses_survivor","title":"Survivor","location":{"directory":"/repo"},"listWorktreeSlug":"root"}}"#.to_vec()
                    } else {
                        br#"{"data":[]}"#.to_vec()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(&payload);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(_) => break,
            }
        }
    });

    let mut rt = rune::Runtime::new(
        crate::init(),
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    let backend = Backend::unauthenticated(&addr).unwrap();
    let project = crate::catalog::Project {
        id: "ws-del-tree".into(),
        path: "/repo".into(),
        temporary: false,
    };
    backend.client.record_session_children(
        &project.id,
        [codenomad_client::http::ChildSession {
            id: "ses_child".into(),
            title: "Child".into(),
            parent_id: "ses_parent".into(),
            updated: 20,
        }],
    );

    // Never answered: the sender outlives the test.
    let (_unanswered, other) = codenomad_client::bounded(1);
    rt.update(|s, tx| {
        crate::gallery::shell::fixture(s);
        let mut ui = workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.project = Some(project.clone());
            l.sessions = vec![
                codenomad_client::catalog::Session {
                    id: "ses_parent".into(),
                    title: "Parent".into(),
                },
                codenomad_client::catalog::Session {
                    id: "ses_deleting".into(),
                    title: "Also Deleting".into(),
                },
                codenomad_client::catalog::Session {
                    id: "ses_survivor".into(),
                    title: "Survivor".into(),
                },
            ];
            l.visits.record("ses_survivor", None, true);
            l.visits.record("ses_parent", None, true);
            l.visits.record("ses_child", None, true);
        }
        workspace::opened(s, &project);
        let mut bound = backend.clone();
        bound.workspace = project.id.clone();
        bound.session = "ses_child".into();
        let _ = workspace::bound(s, &bound);
        s.screen.show_chat();
        s.phase = crate::Phase::Ready;
        fixture_favorites(s, &["ses_child", "ses_survivor"]);
        let owner = s.workspace.as_ref().unwrap().active_key().to_owned();
        for (tab, session) in [
            (owner.as_str(), "ses_child"),
            ("other-server", "ses_parent"),
        ] {
            let mut page =
                crate::preview::SessionPreview::new("https://example.test/".into(), false);
            page.open = true;
            s.preview
                .sessions
                .insert(crate::preview::PreviewKey::new(tab, session), page);
        }
        s.session_actions.expanded.insert("ses_parent".into());
        s.session_actions.expanded.insert("ses_survivor".into());
        // Mark `ses_deleting` as still in-flight in a bulk delete batch so fallback skips it.
        super::under_way(s, "ses_deleting", true, &backend, other.clone());
        request_delete(s, "ses_parent".into(), "Parent".into(), None, tx);
        super::super::actions::confirm_delete(s, tx);
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        rt.update(|s, tx| {
            let _ = crate::launcher::poll(s, tx);
            let _ = poll(s, tx);
        });
        rt.frame(1.0 / 60.0);
        if workspace::active_session(&rt.state) == Some("ses_survivor")
            && rt.state.session_actions.deletions.len() == 1
        {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap();

    let pages: Vec<_> = rt
        .state
        .preview
        .sessions
        .keys()
        .map(|page| page.session.as_str())
        .collect();
    assert_eq!(pages, ["ses_parent"]);
    assert_eq!(
        workspace::active_session(&rt.state),
        Some("ses_survivor"),
        "deleting parent of active subsession via confirm_delete must switch away and skip neighbors that are also being deleted"
    );
    assert!(
        !rt.state.session_actions.favorites.contains("ses_child")
            && rt.state.session_actions.favorites.contains("ses_survivor"),
        "deleting parent must purge descendant from favorites without resetting surviving favorites"
    );
    assert!(
        !rt.state.session_actions.expanded.contains("ses_parent")
            && rt.state.session_actions.expanded.contains("ses_survivor"),
        "deleting parent must clear expanded state without resetting surviving rows"
    );
    let l = rt.state.screen.launcher().unwrap();
    let visits: Vec<&str> = l
        .visits
        .current()
        .into_iter()
        .chain(l.visits.steps(true, None).map(|(_, id)| id))
        .chain(l.visits.steps(false, None).map(|(_, id)| id))
        .collect();
    assert!(
        !visits.contains(&"ses_parent")
            && !visits.contains(&"ses_child")
            && visits.contains(&"ses_survivor"),
        "deleted parent and descendant must be forgotten from Back/Forward visit history while keeping survivor: {visits:?}"
    );

    // When no surviving neighbor exists, deleting the parent must detach the active subsession.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.pending = false;
            l.sessions.clear();
            l.sessions.push(codenomad_client::catalog::Session {
                id: "ses_lone_parent".into(),
                title: "Lone Parent".into(),
            });
            l.connection
                .as_ref()
                .unwrap()
                .client
                .record_session_children(
                    &project.id,
                    [codenomad_client::http::ChildSession {
                        id: "ses_lone_child".into(),
                        title: "Lone Child".into(),
                        parent_id: "ses_lone_parent".into(),
                        updated: 30,
                    }],
                );
        }
        let mut bound = backend.clone();
        bound.workspace = project.id.clone();
        bound.session = "ses_lone_child".into();
        let _ = workspace::bound(s, &bound);
        s.screen.show_chat();
        s.phase = crate::Phase::Ready;
        s.session_actions.deletions.clear();
        super::super::actions::apply_deleted_session(
            s,
            &backend,
            &project.id,
            "ses_lone_parent",
            Vec::new(),
            tx,
        );
    });
    assert_eq!(
        workspace::active_session(&rt.state),
        None,
        "deleting the last parent must detach its active subsession"
    );
}
