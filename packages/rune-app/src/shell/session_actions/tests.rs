use super::{
    FAVORITES_MAX_RETRY_ATTEMPTS, Host, actions::apply_deleted_session, delete_disabled,
    favorites_retry_delay, fixture_favorites, is_composing, is_favorite, is_open, open_rename,
    poll, request_delete, toggle_favorite, toggle_favorites_only,
};
use crate::{
    State, backend::Backend, catalog::Session, gallery::shell::fixture, init, launcher, strings,
    workspace,
};
use codenomad_client::session_actions::{FavoritesReadError, SessionFavoritesSnapshot};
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
    s.session_actions.deleting.insert("first".into());
    s.session_actions
        .delete_writes
        .push(("first".into(), None, false, backend, rx));
    assert!(out.try_send(super::DeleteOutcome::Deleted).is_ok());
    poll(&mut s, &mut tx);
    assert_eq!(workspace::active_session(&s), None);
    workspace::sync_no_session_draft(&mut s);
    assert_eq!(s.draft.text, "unsent first");
}

#[test]
fn debug_shell_parent_delete_warns_for_favorite_child() {
    let mut rt = chat_runtime_with_sidebar("http://127.0.0.1:9/");
    rt.update(|s, tx| {
        let l = s.screen.launcher().unwrap();
        l.connection
            .as_ref()
            .unwrap()
            .client
            .record_session_children(
                &l.project.as_ref().unwrap().id,
                [codenomad_client::http::ChildSession {
                    id: "child".into(),
                    title: "Child".into(),
                    parent_id: "first".into(),
                    updated: 1,
                }],
            );
        fixture_favorites(s, &["child"]);
        request_delete(s, "first".into(), "First".into(), None, tx);
    });
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.find("session-delete-dialog").is_some());
    let warning = strings::with_locale("en", || strings::t("sessionList.favorite.deleteWarning"));
    assert!(rt.accessibility_json().to_string().contains(warning));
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

fn chat_runtime_with_sidebar(base: &str) -> Runtime<State> {
    let mut s = state_with_sessions(base);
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
    rt
}

#[test]
fn transient_favorites_read_failure_backs_off_caps_and_resets() {
    assert_eq!(favorites_retry_delay(0), Duration::from_secs(2));
    assert_eq!(favorites_retry_delay(1), Duration::from_secs(4));
    assert_eq!(favorites_retry_delay(2), Duration::from_secs(8));
    assert_eq!(favorites_retry_delay(3), Duration::from_secs(16));

    // Bind an unaccepted local listener so spawned retry reads remain deterministically in flight
    // across multi-step `rt.frame(...)` advances instead of racing immediate Linux `ECONNREFUSED`.
    let pending_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let pending_base = format!("http://{}/", pending_listener.local_addr().unwrap());
    let mut rt = chat_runtime_with_sidebar(&pending_base);
    let backend = rt
        .state
        .screen
        .launcher()
        .unwrap()
        .connection
        .clone()
        .unwrap();
    let project = rt.state.screen.launcher().unwrap().project.clone().unwrap();
    rt.update(|s, _| {
        s.session_actions.scope_key = Some((backend.base.clone(), project.id.clone(), 0));
        s.session_actions.favorites_attempted = true;
    });
    rt.poll = Some(|s, _, tx| poll(s, tx));

    // Failures 1..=FAVORITES_MAX_RETRY_ATTEMPTS schedule backoff via tx.wake_after and retry when due.
    for attempt in 1..=FAVORITES_MAX_RETRY_ATTEMPTS {
        let expected_secs = favorites_retry_delay(attempt - 1).as_secs_f64();
        let (done_tx, done_rx) = codenomad_client::bounded(1);
        let _ = done_tx.try_send(Err(FavoritesReadError::Transient));
        rt.update(|s, _| {
            s.session_actions.favorites_read = Some((backend.clone(), done_rx));
        });
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.session_actions.favorites_ready);
        assert!(rt.state.session_actions.favorites_refresh_needed);
        assert_eq!(rt.state.session_actions.favorites_retry_attempts, attempt);
        assert!(rt.state.session_actions.favorites_retry_after.is_some());
        let wake = rt
            .wake_deadline()
            .expect("transient failure must schedule wake_after timer via tx");
        let scheduled_secs = wake - rt.clock;
        assert!(
            scheduled_secs > expected_secs - 0.5 && scheduled_secs <= expected_secs + 0.5,
            "attempt {attempt} wake_after must match backoff ({expected_secs}s), got {scheduled_secs}s"
        );
        assert!(
            rt.state.session_actions.favorites_read.is_none(),
            "must wait until backoff deadline before dispatching retry"
        );

        // Once due, advancing the runtime clock past the scheduled wake spawns the retry read.
        rt.update(|s, _| {
            s.session_actions.favorites_retry_after =
                Some(codenomad_client::runtime::Instant::now() - Duration::from_secs(1));
        });
        rt.frame(expected_secs + 0.1);
        assert!(
            rt.state.session_actions.favorites_read.is_some(),
            "due retry attempt {attempt} must spawn a new favorites read"
        );
    }

    // One more transient failure after hitting the cap must park without further retries.
    let (done_tx, done_rx) = codenomad_client::bounded(1);
    let _ = done_tx.try_send(Err(FavoritesReadError::Transient));
    rt.update(|s, _| {
        s.session_actions.favorites_read = Some((backend.clone(), done_rx));
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.session_actions.favorites_refresh_needed);
    assert!(rt.state.session_actions.favorites_retry_after.is_none());
    assert_eq!(
        rt.state.session_actions.favorites_retry_attempts,
        FAVORITES_MAX_RETRY_ATTEMPTS
    );
    assert!(rt.state.session_actions.favorites_read.is_none());
    assert!(
        rt.wake_deadline().is_none(),
        "parked retry cap must not schedule wake_after"
    );

    // Explicit demand (enabling Favorites-only while not ready) unparks and resets retry attempts.
    rt.update(|s, tx| {
        toggle_favorites_only(s, tx);
        let _ = poll(s, tx);
    });
    assert_eq!(rt.state.session_actions.favorites_retry_attempts, 0);
    assert!(rt.state.session_actions.favorites_read.is_some());

    // Success resets backoff state and marks favorites ready.
    let (ok_tx, ok_rx) = codenomad_client::bounded(1);
    let _ = ok_tx.try_send(Ok(SessionFavoritesSnapshot {
        source: "srv-a".into(),
        revision: 1,
        records: HashSet::from(["first".into()]),
    }));
    rt.update(|s, tx| {
        s.session_actions.favorites_retry_attempts = 3;
        s.session_actions.favorites_retry_after =
            Some(codenomad_client::runtime::Instant::now() + Duration::from_secs(10));
        s.session_actions.favorites_read = Some((backend.clone(), ok_rx));
        let _ = poll(s, tx);
    });
    assert!(rt.state.session_actions.favorites_ready);
    assert_eq!(rt.state.session_actions.favorites_retry_attempts, 0);
    assert!(rt.state.session_actions.favorites_retry_after.is_none());
    assert!(is_favorite(&rt.state, "first"));

    // Requesting a refresh (as invalidation/stateChanged does) resets backoff and retries.
    rt.update(|s, tx| {
        s.session_actions.favorites_retry_attempts = FAVORITES_MAX_RETRY_ATTEMPTS;
        s.session_actions.favorites_retry_after =
            Some(codenomad_client::runtime::Instant::now() + Duration::from_secs(30));
        s.session_actions.request_favorites_refresh();
        let _ = poll(s, tx);
    });
    assert_eq!(rt.state.session_actions.favorites_retry_attempts, 0);
    assert!(rt.state.session_actions.favorites_retry_after.is_none());
    assert!(rt.state.session_actions.favorites_read.is_some());

    // Scope reset clears retry state, read flight, and ready/attempted flags.
    rt.update(|s, tx| {
        s.session_actions.favorites_retry_attempts = 2;
        s.session_actions.favorites_retry_after =
            Some(codenomad_client::runtime::Instant::now() + Duration::from_secs(10));
        if let Some(l) = s.screen.launcher_mut() {
            l.connection_generation += 1;
            l.sessions.clear();
        }
        let _ = poll(s, tx);
    });
    assert!(!rt.state.session_actions.favorites_ready);
    assert!(!rt.state.session_actions.favorites_attempted);
    assert_eq!(rt.state.session_actions.favorites_retry_attempts, 0);
    assert!(rt.state.session_actions.favorites_retry_after.is_none());
    assert!(rt.state.session_actions.favorites_read.is_none());
    drop(pending_listener);
}

#[test]
fn permanent_and_unauthorized_favorites_errors_park_without_retrying_or_looping() {
    let mut rt = chat_runtime_with_sidebar("http://127.0.0.1:9/");
    let backend = rt
        .state
        .screen
        .launcher()
        .unwrap()
        .connection
        .clone()
        .unwrap();
    let project = rt.state.screen.launcher().unwrap().project.clone().unwrap();

    // Non-transient error (400/403/404 or parse error) must park immediately without retry.
    let (perm_tx, perm_rx) = codenomad_client::bounded(1);
    let _ = perm_tx.try_send(Err(FavoritesReadError::Permanent));
    rt.update(|s, tx| {
        s.session_actions.scope_key = Some((backend.base.clone(), project.id.clone(), 0));
        s.session_actions.favorites_attempted = true;
        s.session_actions.favorites_read = Some((backend.clone(), perm_rx));
        let _ = poll(s, tx);
    });
    assert!(!rt.state.session_actions.favorites_ready);
    assert!(!rt.state.session_actions.favorites_refresh_needed);
    assert!(rt.state.session_actions.favorites_retry_after.is_none());
    assert_eq!(rt.state.session_actions.favorites_retry_attempts, 0);
    assert!(rt.state.session_actions.favorites_read.is_none());
    assert!(rt.wake_deadline().is_none());

    // HTTP 401 must NOT set favorites_refresh_needed or clear backoff, and must not hot-loop
    // even when active_scope remains unchanged (matching wasm32 pairing::observe behavior).
    let (unauth_tx, unauth_rx) = codenomad_client::bounded(1);
    let _ = unauth_tx.try_send(Err(FavoritesReadError::Unauthorized));
    rt.update(|s, tx| {
        s.session_actions.favorites_retry_attempts = 2;
        s.session_actions.favorites_refresh_needed = true;
        s.session_actions.favorites_read = Some((backend.clone(), unauth_rx));
        let _ = poll(s, tx);
    });
    assert!(!rt.state.session_actions.favorites_refresh_needed);
    assert!(rt.state.session_actions.favorites_retry_after.is_none());
    assert_eq!(
        rt.state.session_actions.favorites_retry_attempts, 2,
        "401 must not clear backoff attempts"
    );
    assert!(rt.state.session_actions.favorites_read.is_none());

    // Keep active_scope intact (simulating wasm32) and poll repeatedly: zero re-dispatches.
    for _ in 0..3 {
        rt.update(|s, tx| {
            if let Some(l) = s.screen.launcher_mut() {
                l.authentication_required = false;
            }
            let _ = poll(s, tx);
        });
        assert!(
            rt.state.session_actions.favorites_read.is_none(),
            "401 must not trigger a hot retry loop when active_scope stays intact"
        );
    }
}

#[test]
fn favorites_retries_pause_while_offline_or_sidebar_hidden() {
    let mut rt = chat_runtime_with_sidebar("http://127.0.0.1:9/");
    let backend = rt
        .state
        .screen
        .launcher()
        .unwrap()
        .connection
        .clone()
        .unwrap();
    let project = rt.state.screen.launcher().unwrap().project.clone().unwrap();

    // While offline (stream_offline or even workspace_stream_generation), due retries do not fire.
    rt.update(|s, tx| {
        s.session_actions.scope_key = Some((backend.base.clone(), project.id.clone(), 0));
        s.session_actions.favorites_attempted = true;
        s.session_actions.favorites_refresh_needed = true;
        s.stream_offline = true;
        let _ = poll(s, tx);
    });
    assert!(rt.state.session_actions.favorites_read.is_none());
    assert!(rt.wake_deadline().is_none());

    rt.update(|s, tx| {
        s.stream_offline = false;
        if let Some(l) = s.screen.launcher_mut() {
            l.workspace_stream_generation = 2;
        }
        let _ = poll(s, tx);
    });
    assert!(
        rt.state.session_actions.favorites_read.is_none(),
        "disconnected catalogue stream generation must suppress favorites retries"
    );

    // While sidebar is hidden (even when favorites_ready is already true), refreshes/retries pause.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.workspace_stream_generation = 1;
        }
        s.session_actions.favorites_ready = true;
        s.session_actions.favorites_refresh_needed = true;
        crate::shell::panels::toggle(s, 0, tx);
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.shell.visible(0), "sidebar should now be hidden");
    rt.update(|s, tx| {
        let _ = poll(s, tx);
    });
    assert!(
        rt.state.session_actions.favorites_read.is_none(),
        "hidden sidebar must not fire favorites refreshes or retries when already ready"
    );
    assert!(
        rt.state.session_actions.favorites_refresh_needed,
        "pending refresh must stay latched while sidebar is hidden"
    );

    // Reopening the sidebar immediately dispatches the latched refresh.
    rt.update(|s, tx| {
        crate::shell::panels::toggle(s, 0, tx);
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.shell.visible(0));
    rt.update(|s, tx| {
        let _ = poll(s, tx);
    });
    assert!(
        rt.state.session_actions.favorites_read.is_some(),
        "reopening sidebar must dispatch latched favorites refresh"
    );
}

#[test]
fn stale_favorites_read_does_not_overwrite_newer_local_put() {
    let mut rt = chat_runtime_with_sidebar("http://127.0.0.1:9/");
    let backend = rt
        .state
        .screen
        .launcher()
        .unwrap()
        .connection
        .clone()
        .unwrap();
    let project = rt.state.screen.launcher().unwrap().project.clone().unwrap();

    rt.update(|s, _| {
        s.session_actions.scope_key = Some((backend.base.clone(), project.id.clone(), 0));
        s.session_actions.favorites_attempted = true;
        s.session_actions.apply_favorites(SessionFavoritesSnapshot {
            source: "srv-a".into(),
            revision: 2,
            records: HashSet::from(["first".into()]),
        });
    });

    // Case A: local PUT (rev 3) settles before an older in-flight GET (rev 2) arrives.
    let (get_tx, get_rx) = codenomad_client::bounded(1);
    let (put_tx, put_rx) = codenomad_client::bounded(1);
    let _ = put_tx.try_send(Ok(SessionFavoritesSnapshot {
        source: "srv-a".into(),
        revision: 3,
        records: HashSet::from(["first".into(), "second".into()]),
    }));
    rt.update(|s, tx| {
        s.session_actions.favorites_read = Some((backend.clone(), get_rx));
        s.session_actions.favorites_pending.insert("second".into());
        s.session_actions
            .favorite_writes
            .push(("second".into(), backend.clone(), put_rx));
        let _ = poll(s, tx);
    });
    assert!(is_favorite(&rt.state, "second"));
    assert_eq!(rt.state.session_actions.favorites_revision, 3);

    let _ = get_tx.try_send(Ok(SessionFavoritesSnapshot {
        source: "srv-a".into(),
        revision: 2,
        records: HashSet::from(["first".into()]),
    }));
    rt.update(|s, tx| {
        let _ = poll(s, tx);
    });
    assert!(
        is_favorite(&rt.state, "second"),
        "stale GET settling after newer PUT must not revert favorites"
    );
    assert_eq!(rt.state.session_actions.favorites_revision, 3);

    // Case B: stale GET (rev 4) and newer local PUT (rev 5) settle on the same poll.
    let (get2_tx, get2_rx) = codenomad_client::bounded(1);
    let (put2_tx, put2_rx) = codenomad_client::bounded(1);
    let _ = get2_tx.try_send(Ok(SessionFavoritesSnapshot {
        source: "srv-a".into(),
        revision: 4,
        records: HashSet::from(["first".into()]),
    }));
    let _ = put2_tx.try_send(Ok(SessionFavoritesSnapshot {
        source: "srv-a".into(),
        revision: 5,
        records: HashSet::from(["second".into()]),
    }));
    rt.update(|s, tx| {
        s.session_actions.favorites_read = Some((backend.clone(), get2_rx));
        s.session_actions.favorites_pending.insert("second".into());
        s.session_actions
            .favorite_writes
            .push(("second".into(), backend.clone(), put2_rx));
        let _ = poll(s, tx);
    });
    assert!(!is_favorite(&rt.state, "first"));
    assert!(is_favorite(&rt.state, "second"));
    assert_eq!(rt.state.session_actions.favorites_revision, 5);
}

#[test]
fn catalogue_watch_storage_state_changed_drives_poll_and_coalesces_mid_flight_read() {
    use std::sync::{Arc, Mutex, mpsc};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}/", listener.local_addr().unwrap());

    let (sse_tx, sse_rx) = mpsc::channel::<String>();
    let (sse_ready_tx, sse_ready_rx) = mpsc::channel::<()>();
    let (hold_entered_tx, hold_entered_rx) = mpsc::channel::<()>();
    let (hold_release_tx, hold_release_rx) = mpsc::channel::<()>();
    let recorded_paths: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let recorded_for_server = recorded_paths.clone();

    let server = thread::spawn(move || {
        let mut sse_handle = None;
        let mut hold_release = Some(hold_release_rx);
        let mut fav_count = 0usize;
        for incoming in listener.incoming() {
            let Ok(mut stream) = incoming else {
                break;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buf = [0u8; 4096];
            let Ok(n) = stream.read(&mut buf) else {
                continue;
            };
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("")
                .to_owned();

            if path == "/api/events" || path.starts_with("/api/events?") {
                let header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n: open\n\n";
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.flush();
                let _ = sse_ready_tx.send(());
                let rx = sse_rx;
                sse_handle = Some(thread::spawn(move || {
                    while let Ok(payload) = rx.recv() {
                        let frame = format!("data: {payload}\n\n");
                        if stream.write_all(frame.as_bytes()).is_err() || stream.flush().is_err() {
                            break;
                        }
                    }
                }));
                break;
            }
        }

        // Serve favorites reads in parallel with the open SSE stream.
        for incoming in listener.incoming() {
            let Ok(mut stream) = incoming else {
                break;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buf = [0u8; 4096];
            let Ok(n) = stream.read(&mut buf) else {
                continue;
            };
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("")
                .to_owned();
            if path.contains("/session-favorites") {
                fav_count += 1;
                recorded_for_server.lock().unwrap().push(path);
                let body = match fav_count {
                    1 => r#"{"source":"srv-a","revision":1,"records":{"first":{}}}"#,
                    2 => r#"{"source":"srv-a","revision":2,"records":{"first":{},"second":{}}}"#,
                    3 => {
                        // Hold response #3 so a mid-flight storage.stateChanged can arrive first.
                        let _ = hold_entered_tx.send(());
                        if let Some(rx) = hold_release.take() {
                            let _ = rx.recv_timeout(Duration::from_secs(5));
                        }
                        r#"{"source":"srv-a","revision":3,"records":{"second":{}}}"#
                    }
                    _ => r#"{"source":"srv-a","revision":4,"records":{"first":{}}}"#,
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
                if fav_count >= 4 {
                    break;
                }
            }
        }
        if let Some(handle) = sse_handle {
            let _ = handle.join();
        }
    });

    let mut rt = chat_runtime_with_sidebar(&addr);
    let backend = rt
        .state
        .screen
        .launcher()
        .unwrap()
        .connection
        .clone()
        .unwrap();
    let (watch, watch_task) =
        codenomad_client::stream::CatalogueWatch::new(backend, rt.state.wake.clone());
    crate::platform::spawn(watch_task);
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.catalogue_watch = Some(watch);
        }
    });

    sse_ready_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("CatalogueWatch must open /api/events");

    // Wait for CatalogueWatch's initial Opened/reconnected signal to settle and drain it so
    // step 1 exercises the initial load cleanly before live storage.stateChanged frames arrive.
    let open_deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < open_deadline {
        let opened = rt
            .state
            .screen
            .launcher()
            .and_then(|l| l.catalogue_watch.as_ref())
            .is_some_and(|w| w.take_workspace_events().0 > 0);
        if opened {
            if let Some(w) = rt
                .state
                .screen
                .launcher()
                .and_then(|l| l.catalogue_watch.as_ref())
            {
                let _ = w.take_session_favorites_changed();
            }
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }

    let poll_until = |rt: &mut Runtime<State>, label: &str, pred: &dyn Fn(&State) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            rt.update(|s, tx| {
                let _ = poll(s, tx);
            });
            if pred(&rt.state) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!(
            "timed out waiting for {label}: ready={} rev={} in_flight={} refresh_needed={} paths={:?}",
            rt.state.session_actions.favorites_ready,
            rt.state.session_actions.favorites_revision,
            rt.state.session_actions.favorites_read.is_some(),
            rt.state.session_actions.favorites_refresh_needed,
            recorded_paths.lock().unwrap()
        );
    };

    // 1. Initial load uses reconcile=1 and settles rev 1.
    poll_until(&mut rt, "initial rev 1", &|s| {
        s.session_actions.favorites_ready
            && s.session_actions.favorites_revision == 1
            && s.session_actions.favorites_read.is_none()
    });
    assert!(is_favorite(&rt.state, "first"));
    assert!(!is_favorite(&rt.state, "second"));

    // 2. Cross-window storage.stateChanged (owner: "sessionFavorites") drives poll with reconcile=false.
    sse_tx
        .send(r#"{"type":"storage.stateChanged","owner":"sessionFavorites"}"#.into())
        .unwrap();
    poll_until(&mut rt, "sessionFavorites rev 2", &|s| {
        s.session_actions.favorites_revision == 2 && s.session_actions.favorites_read.is_none()
    });
    assert!(is_favorite(&rt.state, "first"));
    assert!(is_favorite(&rt.state, "second"));

    // 3. Cross-window storage.stateChanged (owner: "*") triggers read #3, which is held in flight.
    sse_tx
        .send(r#"{"type":"storage.stateChanged","owner":"*"}"#.into())
        .unwrap();
    poll_until(&mut rt, "wildcard read #3 in flight", &|s| {
        s.session_actions.favorites_read.is_some()
    });
    hold_entered_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("read #3 must reach server");

    // 4. While read #3 is in flight, another storage.stateChanged arrives and is latched by poll.
    sse_tx
        .send(r#"{"type":"storage.stateChanged","owner":"sessionFavorites"}"#.into())
        .unwrap();
    poll_until(&mut rt, "mid-flight refresh_needed latched", &|s| {
        s.session_actions.favorites_refresh_needed && s.session_actions.favorites_read.is_some()
    });

    // Release read #3 and wait until the response settles into the channel, then run a single poll:
    // because favorites_read is polled BEFORE dispatch, read #4 must spawn on the SAME poll.
    hold_release_tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut coalesced_on_same_poll = false;
    while Instant::now() < deadline {
        rt.update(|s, tx| {
            let _ = poll(s, tx);
        });
        if rt.state.session_actions.favorites_revision == 3 {
            assert!(
                rt.state.session_actions.favorites_read.is_some(),
                "mid-flight storage.stateChanged must dispatch trailing refresh on the same poll"
            );
            assert!(!rt.state.session_actions.favorites_refresh_needed);
            coalesced_on_same_poll = true;
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        coalesced_on_same_poll,
        "read #3 must settle and immediately dispatch trailing read #4"
    );

    // Trailing read #4 completes and updates favorites to rev 4.
    poll_until(&mut rt, "trailing rev 4", &|s| {
        s.session_actions.favorites_revision == 4 && s.session_actions.favorites_read.is_none()
    });
    assert!(is_favorite(&rt.state, "first"));
    assert!(!is_favorite(&rt.state, "second"));

    drop(sse_tx);
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.catalogue_watch = None;
        }
    });
    server.join().unwrap();

    let paths = recorded_paths.lock().unwrap().clone();
    assert_eq!(paths.len(), 4);
    assert!(
        paths[0].ends_with("/session-favorites?reconcile=1"),
        "initial read must request reconcile=1, got {}",
        paths[0]
    );
    for (idx, path) in paths.iter().enumerate().skip(1) {
        assert!(
            path.ends_with("/session-favorites"),
            "refresh #{} while already ready must use reconcile=false, got {path}",
            idx + 1
        );
    }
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
        s.session_actions.expanded.insert("ses_parent".into());
        s.session_actions.expanded.insert("ses_survivor".into());
        // Mark `ses_deleting` as still in-flight in a bulk delete batch so fallback skips it.
        s.session_actions.deleting.insert("ses_deleting".into());
        request_delete(s, "ses_parent".into(), "Parent".into(), None, tx);
        super::actions::confirm_delete(s, tx);
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        rt.update(|s, tx| {
            let _ = crate::launcher::poll(s, tx);
            let _ = poll(s, tx);
        });
        rt.frame(1.0 / 60.0);
        if workspace::active_session(&rt.state) == Some("ses_survivor") {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap();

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
        s.session_actions.deleting.clear();
        super::actions::apply_deleted_session(s, "ses_lone_parent", None, tx);
    });
    assert_eq!(
        workspace::active_session(&rt.state),
        None,
        "deleting the last parent must detach its active subsession"
    );
}

#[test]
fn bulk_delete_abort_clears_remaining_without_inflating_error_count() {
    let mut rt = rune::Runtime::new(
        crate::init(),
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    let backend = Backend::unauthenticated("http://127.0.0.1:9999").unwrap();
    rt.update(|s, tx| {
        crate::gallery::shell::fixture(s);
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
        }
        fixture_favorites(s, &[]);

        // A non-auth failure aborting subsequent items must report only the single failed item.
        let (tx4, rx4) = codenomad_client::bounded(1);
        let (tx5, rx5) = codenomad_client::bounded(1);
        s.session_actions.deleting.insert("ses_4".into());
        s.session_actions.deleting.insert("ses_5".into());
        s.session_actions
            .delete_writes
            .push(("ses_4".into(), None, true, backend.clone(), rx4));
        s.session_actions
            .delete_writes
            .push(("ses_5".into(), None, true, backend.clone(), rx5));
        let _ = tx4.try_send(super::DeleteOutcome::Failed);
        let _ = tx5.try_send(super::DeleteOutcome::Aborted);
        let _ = poll(s, tx);
        assert!(s.session_actions.deleting.is_empty());
        let msgs = s.notifications.queued_messages();
        assert_eq!(msgs.len(), 1);
        assert!(
            msgs[0].1.contains('1') && !msgs[0].1.contains('2'),
            "aborted sibling must not inflate bulk delete failure count: {:?}",
            msgs[0].1
        );

        // An Unauthorized abort must clear remaining siblings without adding a bulk-delete error.
        let (tx1, rx1) = codenomad_client::bounded(1);
        let (tx2, rx2) = codenomad_client::bounded(1);
        let (tx3, rx3) = codenomad_client::bounded(1);
        s.session_actions.deleting.insert("ses_1".into());
        s.session_actions.deleting.insert("ses_2".into());
        s.session_actions.deleting.insert("ses_3".into());
        s.session_actions
            .delete_writes
            .push(("ses_1".into(), None, true, backend.clone(), rx1));
        s.session_actions
            .delete_writes
            .push(("ses_2".into(), None, true, backend.clone(), rx2));
        s.session_actions
            .delete_writes
            .push(("ses_3".into(), None, true, backend.clone(), rx3));
        let _ = tx1.try_send(super::DeleteOutcome::Unauthorized);
        let _ = tx2.try_send(super::DeleteOutcome::Aborted);
        let _ = tx3.try_send(super::DeleteOutcome::Aborted);
        let _ = poll(s, tx);
        assert!(
            s.session_actions.deleting.is_empty(),
            "aborted bulk delete siblings must clear deleting markers"
        );
        assert_eq!(
            s.notifications.queued_messages().len(),
            1,
            "unauthorized bulk delete abort must not emit a spurious bulk-delete error notification"
        );
        assert!(
            s.screen.launcher().unwrap().authentication_required,
            "unauthorized delete outcome must actually trigger authentication handling"
        );
    });
}

#[test]
fn partial_and_same_tick_bulk_delete_flush_refresh_and_skip_siblings() {
    let mut rt = rune::Runtime::new(
        crate::init(),
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    let backend = Backend::unauthenticated("http://127.0.0.1:9999").unwrap();
    rt.update(|s, tx| {
        crate::gallery::shell::fixture(s);
        let project = s.screen.launcher().unwrap().project.clone().unwrap();
        let mut ui = workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.sessions = vec![
                Session {
                    id: "ses_1".into(),
                    title: "One".into(),
                },
                Session {
                    id: "ses_2".into(),
                    title: "Two".into(),
                },
                Session {
                    id: "ses_3".into(),
                    title: "Three".into(),
                },
            ];
            l.show_search = true;
            l.search.text = "ses".into();
        }
        workspace::opened(s, &project);
        fixture_favorites(s, &[]);
        crate::launcher::search::receive_fixture(
            s,
            vec![
                codenomad_client::catalog::Member {
                    session: Session {
                        id: "ses_1".into(),
                        title: "One".into(),
                    },
                    directory: project.path.clone(),
                    parent: None,
                    updated: 30,
                    archived: false,
                    interrupted_idle: None,
                },
                codenomad_client::catalog::Member {
                    session: Session {
                        id: "ses_2".into(),
                        title: "Two".into(),
                    },
                    directory: project.path.clone(),
                    parent: None,
                    updated: 20,
                    archived: false,
                    interrupted_idle: None,
                },
                codenomad_client::catalog::Member {
                    session: Session {
                        id: "ses_3".into(),
                        title: "Three".into(),
                    },
                    directory: project.path.clone(),
                    parent: None,
                    updated: 10,
                    archived: false,
                    interrupted_idle: None,
                },
            ],
        );
        assert!(crate::launcher::search::Search::confirmed(
            s,
            s.screen.launcher().unwrap()
        ));

        // Partial batch: ses_1 deletes on tick 1 while ses_2 is still in flight, then ses_2 fails.
        let (tx1, rx1) = codenomad_client::bounded(1);
        let (tx2, rx2) = codenomad_client::bounded(1);
        s.session_actions.deleting.insert("ses_1".into());
        s.session_actions.deleting.insert("ses_2".into());
        s.session_actions
            .delete_writes
            .push(("ses_1".into(), None, true, backend.clone(), rx1));
        s.session_actions
            .delete_writes
            .push(("ses_2".into(), None, true, backend.clone(), rx2));
        let _ = tx1.try_send(super::DeleteOutcome::Deleted);
        let _ = poll(s, tx);
        assert!(
            s.session_actions.delete_refresh_pending,
            "partial batch completion must record a pending deferred refresh"
        );
        assert!(
            crate::launcher::search::Search::confirmed(s, s.screen.launcher().unwrap()),
            "search results must stay confirmed until the batch finishes"
        );
        let _ = tx2.try_send(super::DeleteOutcome::Failed);
        let _ = poll(s, tx);
        assert!(
            !s.session_actions.delete_refresh_pending,
            "deferred refresh must flush when remaining batch items fail"
        );
        assert!(
            !crate::launcher::search::Search::confirmed(s, s.screen.launcher().unwrap()),
            "flushing deferred refresh must invalidate search results"
        );
    });
}
