use super::{
    Host, actions::apply_deleted_session, delete_disabled, fixture_favorites, is_composing,
    is_favorite, is_open, open_rename, poll, request_delete, toggle_favorite,
};
use crate::{
    State, backend::Backend, catalog::Session, gallery::shell::fixture, init, launcher, strings,
    workspace,
};
use codenomad_client::session_actions::SessionFavoritesSnapshot;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use std::{
    collections::HashSet,
    io::{Read, Write},
    net::TcpListener,
    rc::Rc,
    thread,
    time::{Duration, Instant},
};

fn state_with_sessions(base: &str) -> State {
    let mut s = init();
    fixture(&mut s);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let backend = Backend::unauthenticated(base).unwrap();
    let mut ui = workspace::Ui::new();
    ui.mark_ready();
    s.workspace = Some(ui);
    workspace::opened(&mut s, &project);
    let _ = workspace::bound(&mut s, &backend);
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(backend);
        l.sessions = vec![
            Session {
                id: "first".into(),
                title: "First".into(),
            },
            Session {
                id: "second".into(),
                title: "Second".into(),
            },
        ];
    }
    s
}

#[test]
fn favorites_fence_rejects_stale_equal_revisions_and_retired_sources() {
    let mut host = Host::default();
    assert!(host.apply_favorites(SessionFavoritesSnapshot {
        source: "srv-a".into(),
        revision: 2,
        records: HashSet::from(["s1".into()]),
    }));
    // Equal or older revision on the same source must be ignored.
    assert!(!host.apply_favorites(SessionFavoritesSnapshot {
        source: "srv-a".into(),
        revision: 2,
        records: HashSet::from(["stale".into()]),
    }));
    assert!(!host.apply_favorites(SessionFavoritesSnapshot {
        source: "srv-a".into(),
        revision: 1,
        records: HashSet::from(["older".into()]),
    }));
    assert!(host.favorites.contains("s1"));

    // Switching to a new source retires the previous source permanently in this scope.
    assert!(host.apply_favorites(SessionFavoritesSnapshot {
        source: "srv-b".into(),
        revision: 1,
        records: HashSet::from(["s2".into()]),
    }));
    assert!(host.favorites.contains("s2"));
    assert!(!host.favorites.contains("s1"));
    assert!(!host.apply_favorites(SessionFavoritesSnapshot {
        source: "srv-a".into(),
        revision: 99,
        records: HashSet::from(["revived".into()]),
    }));
    assert!(host.favorites.contains("s2"));
}

#[test]
fn rename_respects_escape_and_ime_and_delete_ignores_escape_and_scope_change_dismisses() {
    let s = state_with_sessions("http://127.0.0.1:9/");
    let mut rt = Runtime::new(
        s,
        |s, cx| strings::with_locale("en", || crate::view(s, cx)),
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.on_key = Some(|s, ev, tx| strings::with_locale("en", || crate::shell::keys(s, ev, tx)));
    rt.update(|s, _| fixture_favorites(s, &["first"]));
    rt.frame(1.0 / 60.0);

    // Open rename dialog, simulate active IME composition -> Escape & Enter must not close/submit.
    rt.update(|s, tx| {
        open_rename(
            s,
            "first".into(),
            "First".into(),
            Some("session-rename-first".into()),
            tx,
        );
    });
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    rt.ime(rune::edit::Ime::Preedit("kan".into(), None, Vec::new()));
    rt.frame(1.0 / 60.0);
    assert!(is_composing(&rt.state));
    let esc = KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    };
    rt.key(esc.clone());
    rt.frame(1.0 / 60.0);
    rt.key_up(esc.clone());
    assert!(
        is_open(&rt.state),
        "Escape during IME preedit must not dismiss rename modal"
    );

    // End IME composition -> Escape closes rename dialog cleanly.
    rt.ime(rune::edit::Ime::Preedit(String::new(), None, Vec::new()));
    rt.frame(1.0 / 60.0);
    assert!(!is_composing(&rt.state));
    rt.key(esc.clone());
    rt.frame(1.0 / 60.0);
    rt.key_up(esc.clone());
    assert!(!is_open(&rt.state));

    // Non-dismissible delete dialog ignores Escape, then scope change dismisses it.
    rt.update(|s, tx| {
        request_delete(
            s,
            "first".into(),
            "First".into(),
            Some("session-delete-first".into()),
            tx,
        );
    });
    rt.frame(1.0 / 60.0);
    assert!(is_open(&rt.state));
    rt.key(esc.clone());
    rt.frame(1.0 / 60.0);
    rt.key_up(esc);
    assert!(
        is_open(&rt.state),
        "non-dismissible delete confirmation must ignore Escape"
    );

    // Changing input scope dismisses the modal on poll without dispatching delete.
    rt.update(|s, tx| {
        s.input_scope = Rc::new(());
        let _ = poll(s, tx);
    });
    assert!(!is_open(&rt.state));
}

#[test]
fn unauthorized_401_triggers_auth_recovery_and_active_delete_falls_back_to_neighbor() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = format!("http://{}/", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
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
    let deadline = Instant::now() + Duration::from_secs(5);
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
        let deadline = Instant::now() + Duration::from_secs(5);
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
        apply_deleted_session(s, "first", None, tx);
    });
    let bind_deadline = Instant::now() + Duration::from_secs(5);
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
        apply_deleted_session(s, "first", None, tx);
    });
    let stream_deadline = Instant::now() + Duration::from_secs(5);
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
fn switching_projects_keeps_each_projects_expanded_rows() {
    let mut host = Host::default();
    let a = ("http://a".to_owned(), "project-a".to_owned());
    let b = ("http://a".to_owned(), "project-b".to_owned());
    host.reset_scope(Some((a.0.clone(), a.1.clone(), 1)));
    host.expanded.insert("ses_parent".into());
    // A's active session already opened its path; the user may have folded it since.
    host.last_active_session = Some("ses_child".into());
    host.reset_scope(Some((b.0.clone(), b.1.clone(), 1)));
    assert!(
        host.expanded.is_empty(),
        "another project starts with its own rows"
    );
    assert_eq!(host.last_active_session, None);
    host.expanded.insert("ses_other".into());
    // A reconnection bumps the generation; the project's rows stay.
    host.reset_scope(Some((a.0.clone(), a.1.clone(), 2)));
    assert_eq!(host.expanded, HashSet::from(["ses_parent".to_owned()]));
    assert_eq!(host.last_active_session.as_deref(), Some("ses_child"));
    host.reset_scope(Some((b.0, b.1, 2)));
    assert_eq!(host.expanded, HashSet::from(["ses_other".to_owned()]));
}

#[test]
fn expand_ancestors_retries_when_ancestor_arrives_on_more_page_or_linked_reload() {
    let mut s = state_with_sessions("http://127.0.0.1:9");
    let (backend, project) = {
        let l = s.screen.launcher().unwrap();
        (l.connection.clone().unwrap(), l.project.clone().unwrap())
    };
    backend.client.record_session_children(
        &project.id,
        [codenomad_client::http::ChildSession {
            id: "deep-child".into(),
            title: "Deep Child".into(),
            parent_id: "root-page2".into(),
            updated: 20,
        }],
    );
    let mut child_backend = backend.clone();
    child_backend.workspace = project.id.clone();
    child_backend.session = "deep-child".into();
    let _ = workspace::bound(&mut s, &child_backend);

    // 1. First attempt fails because `root-page2` is not yet in `l.sessions` or `l.linked.rows`.
    let epoch_before = s.screen.launcher().unwrap().listing_epoch;
    assert!(!super::filters::expand_ancestors_for_active(&mut s));
    assert!(!super::is_expanded(&s, "root-page2"));
    assert!(s.session_actions.last_expand_attempt.is_some());

    // 2. A `more == true` page adds `root-page2` without bumping `listing_epoch`.
    s.screen.launcher_mut().unwrap().apply_background_page(
        "cursor-page2",
        crate::catalog::Sessions {
            rows: vec![Session {
                id: "root-page2".into(),
                title: "Root on Page 2".into(),
            }],
            next: None,
        },
        Some("deep-child"),
    );
    assert_eq!(
        s.screen.launcher().unwrap().listing_epoch,
        epoch_before,
        "more == true page preserves listing_epoch"
    );
    assert!(
        super::filters::expand_ancestors_for_active(&mut s),
        "expand_ancestors_for_active must retry and succeed after a more == true page"
    );
    assert!(super::is_expanded(&s, "root-page2"));

    // 3. Equal-length linked reload with a new root also invalidates `last_expand_attempt`.
    backend.client.record_session_children(
        &project.id,
        [codenomad_client::http::ChildSession {
            id: "linked-child".into(),
            title: "Linked Child".into(),
            parent_id: "linked-root-b".into(),
            updated: 30,
        }],
    );
    child_backend.session = "linked-child".into();
    let _ = workspace::bound(&mut s, &child_backend);
    {
        let l = s.screen.launcher_mut().unwrap();
        l.linked.rows = vec![Session {
            id: "linked-root-a".into(),
            title: "Linked A".into(),
        }];
        l.bump_sessions_revision();
    }
    assert!(!super::filters::expand_ancestors_for_active(&mut s));
    assert!(!super::is_expanded(&s, "linked-root-b"));
    {
        let l = s.screen.launcher_mut().unwrap();
        l.linked.rows = vec![Session {
            id: "linked-root-b".into(),
            title: "Linked B".into(),
        }];
        l.bump_sessions_revision();
    }
    assert!(
        super::filters::expand_ancestors_for_active(&mut s),
        "equal-length linked reload must invalidate last_expand_attempt"
    );
    assert!(super::is_expanded(&s, "linked-root-b"));
}

#[test]
fn transient_favorites_read_failure_schedules_retry_instead_of_disabling_forever() {
    let mut s = state_with_sessions("http://127.0.0.1:9/");
    s.screen.show_chat();
    let mut rt = Runtime::new(
        s,
        |s, cx| strings::with_locale("en", || crate::view(s, cx)),
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state.shell.visible(0),
        "sidebar must be visible in fixture"
    );
    let backend = rt
        .state
        .screen
        .launcher()
        .unwrap()
        .connection
        .clone()
        .unwrap();
    let project = rt.state.screen.launcher().unwrap().project.clone().unwrap();
    let (done_tx, done_rx) = codenomad_client::bounded(1);
    let _ = done_tx.try_send(Err(false));

    rt.update(|s, tx| {
        s.session_actions.scope_key = Some((backend.base.clone(), project.id.clone(), 0));
        s.session_actions.favorites_attempted = true;
        s.session_actions.favorites_read = Some((backend.clone(), done_rx));
        let _ = poll(s, tx);
    });

    assert!(
        !rt.state.session_actions.favorites_ready,
        "failed read must not mark favorites ready"
    );
    assert!(
        rt.state.session_actions.favorites_refresh_needed,
        "transient failure must queue a retry instead of permanently disabling favorites"
    );
    assert!(
        rt.state.session_actions.favorites_retry_after.is_some(),
        "transient failure must schedule backoff retry deadline"
    );
    assert_eq!(rt.state.session_actions.favorites_retry_backoff_secs, 2);

    // Once the retry deadline is due, poll must spawn a retry read.
    rt.update(|s, tx| {
        s.session_actions.favorites_retry_after =
            Some(codenomad_client::runtime::Instant::now() - std::time::Duration::from_secs(1));
        let _ = poll(s, tx);
    });
    assert!(
        rt.state.session_actions.favorites_read.is_some(),
        "due retry must spawn a new favorites read"
    );
}
