use super::super::*;
use super::{MockCleanupServer, cleanup_runtime, drive_cleanup, settle};
use crate::{catalog::Session, strings};
use serde_json::json;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn mid_preflight_local_draft_blocks_delete_dispatch() {
    let server = MockCleanupServer::start(|first| {
        if first.starts_with("POST /api/workspaces/ws-clean/session-cleanup/") {
            return (200, json!({"deleted": true}));
        }
        if first.contains("/message?") {
            return (200, json!({"data": [], "cursor": {}}));
        }
        if first.starts_with("GET /workspaces/ws-clean/instance/api/session/ses_race HTTP/") {
            return (
                200,
                json!({"data": {"id": "ses_race", "projectID": "proj-1", "location": {"directory": "/repo"}, "time": {"updated": 1}}}),
            );
        }
        if first.contains("/inbox") {
            return (200, json!({"data": []}));
        }
        if first.contains("parentID=") {
            return (200, json!({"data": [], "cursor": {}}));
        }
        if first.contains("/api/session/active") {
            return (200, json!({"data": {}}));
        }
        (404, json!({}))
    });

    let mut rt = cleanup_runtime(
        server.backend.clone(),
        vec![Session {
            id: "ses_race".into(),
            title: "Race".into(),
        }],
        None,
    );

    rt.update(|s, tx| {
        assert!(open_confirm(s, None, tx));
        confirm(s, tx);
    });

    // Immediately make ses_race active before poll processes Verified(Ok(true)).
    let race_backend = Backend {
        workspace: "ws-clean".into(),
        session: "ses_race".into(),
        ..server.backend.clone()
    };
    workspace::bound(&mut rt.state, &race_backend);

    drive_cleanup(&mut rt);

    assert!(
        !server
            .requests()
            .iter()
            .any(|r| r.starts_with("POST /api/workspaces/ws-clean/session-cleanup/ses_race")),
        "delete must not be dispatched after session became active mid-preflight"
    );
    assert_eq!(rt.state.screen.launcher().unwrap().sessions.len(), 1);
}

#[test]
fn activating_session_during_inflight_preflight_aborts_http_request() {
    let (get_seen_tx, get_seen_rx) = std::sync::mpsc::channel::<()>();
    let (client_closed_tx, client_closed_rx) = std::sync::mpsc::channel::<bool>();
    let saw_post = Arc::new(AtomicBool::new(false));
    let saw_post_flag = saw_post.clone();
    let release = Arc::new(AtomicBool::new(false));
    let release_flag = release.clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    let handle = thread::spawn(move || {
        while !stop_flag.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let Ok(n) = stream.read(&mut buf) else {
                continue;
            };
            if n == 0 {
                continue;
            }
            let req = String::from_utf8_lossy(&buf[..n]);
            let first = req.lines().next().unwrap_or("");
            if first.starts_with("POST /api/workspaces/ws-clean/session-cleanup/") {
                saw_post_flag.store(true, Ordering::SeqCst);
            }
            if first.starts_with("GET /workspaces/ws-clean/instance/api/session/ses_abort HTTP/") {
                let _ = get_seen_tx.send(());
                // Observe the client dropping/closing the HTTP socket BEFORE any response is sent.
                let _ = stream.set_read_timeout(Some(Duration::from_millis(50)));
                let mut probe = [0u8; 16];
                let mut closed = false;
                let deadline = Instant::now() + Duration::from_secs(3);
                while !release_flag.load(Ordering::SeqCst) && Instant::now() < deadline {
                    match stream.read(&mut probe) {
                        Ok(0) => {
                            closed = true;
                            break;
                        }
                        Ok(_) => {}
                        Err(err)
                            if matches!(
                                err.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) => {}
                        Err(err)
                            if matches!(
                                err.kind(),
                                std::io::ErrorKind::ConnectionReset
                                    | std::io::ErrorKind::ConnectionAborted
                                    | std::io::ErrorKind::BrokenPipe
                                    | std::io::ErrorKind::UnexpectedEof
                            ) =>
                        {
                            closed = true;
                            break;
                        }
                        Err(err) => {
                            panic!("unexpected socket read error while awaiting abort: {err}");
                        }
                    }
                }
                let _ = client_closed_tx.send(closed);
                continue;
            }
            let body = if first.contains("/message?") {
                json!({"data": [], "cursor": {}})
            } else {
                json!({})
            };
            let payload = body.to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    let mut rt = cleanup_runtime(
        backend.clone(),
        vec![Session {
            id: "ses_abort".into(),
            title: "Abort".into(),
        }],
        None,
    );

    rt.update(|s, tx| {
        assert!(open_confirm(s, None, tx));
        confirm(s, tx);
    });

    // Wait until the preflight GET /session/ses_abort reaches the server and blocks.
    let mut saw_get = false;
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if get_seen_rx.try_recv().is_ok() {
            saw_get = true;
            break;
        }
        rt.update(|s, tx| {
            let _ = strings::with_locale("en", || poll(s, tx));
        });
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        saw_get,
        "expected preflight GET /session/ses_abort to arrive"
    );

    // Bind ses_abort synchronously WITHOUT calling blank_cleanup::poll:
    // workspace::bound must cancel the in-flight HTTP preflight and never send POST.
    let bound = Backend {
        workspace: "ws-clean".into(),
        session: "ses_abort".into(),
        ..backend
    };
    workspace::bound(&mut rt.state, &bound);
    assert_eq!(
        client_closed_rx.recv_timeout(Duration::from_secs(3)),
        Ok(true),
        "expected in-flight preflight socket to close immediately on workspace::bound"
    );

    rt.update(|s, tx| {
        let _ = strings::with_locale("en", || poll(s, tx));
    });
    assert!(!rt.state.blank_cleanup.is_sweeping());
    assert!(!saw_post.load(Ordering::SeqCst));
    assert_eq!(rt.state.screen.launcher().unwrap().sessions.len(), 1);
    assert!(
        !rt.elements()
            .iter()
            .any(|el| el.text.as_deref().is_some_and(|t| t.contains("Cleaned up")))
    );

    release.store(true, Ordering::SeqCst);
    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}

#[test]
fn opening_session_during_inflight_delete_is_refused_and_preserves_post_outcome() {
    let (post_seen_tx, post_seen_rx) = std::sync::mpsc::channel::<()>();
    let release = Arc::new(AtomicBool::new(false));
    let release_flag = release.clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    let handle = thread::spawn(move || {
        while !stop_flag.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let Ok(n) = stream.read(&mut buf) else {
                continue;
            };
            if n == 0 {
                continue;
            }
            let req = String::from_utf8_lossy(&buf[..n]);
            let first = req.lines().next().unwrap_or("");
            if first.starts_with("POST /api/workspaces/ws-clean/session-cleanup/ses_del") {
                let _ = post_seen_tx.send(());
                let deadline = Instant::now() + Duration::from_secs(30);
                while !release_flag.load(Ordering::SeqCst) && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(10));
                }
                let payload = json!({"deleted": true}).to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                continue;
            }
            let body = if first.contains("/message?") {
                json!({"data": [], "cursor": {}})
            } else if first
                .starts_with("GET /workspaces/ws-clean/instance/api/session/ses_del HTTP/")
            {
                json!({"data": {"id": "ses_del", "projectID": "proj-1", "location": {"directory": "/repo"}, "time": {"updated": 1}}})
            } else if first.contains("/inbox") {
                json!({"data": []})
            } else if first.contains("parentID=") {
                json!({"data": [], "cursor": {}})
            } else if first.contains("/api/session/active") {
                json!({"data": {}})
            } else {
                json!({})
            };
            let payload = body.to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    let mut rt = cleanup_runtime(
        backend,
        vec![Session {
            id: "ses_del".into(),
            title: "Deleting".into(),
        }],
        None,
    );

    rt.update(|s, tx| {
        assert!(open_confirm(s, None, tx));
        confirm(s, tx);
    });

    // Advance preflight until the POST reaches the server and blocks.
    let mut saw_post = false;
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if post_seen_rx.try_recv().is_ok() {
            saw_post = true;
            break;
        }
        rt.update(|s, tx| {
            let _ = strings::with_locale("en", || poll(s, tx));
        });
        thread::sleep(Duration::from_millis(10));
    }
    assert!(saw_post, "expected POST /session-cleanup/ses_del to arrive");

    // Attempting to open ses_del while its POST deletion is in flight must be refused
    // and must NOT abort or discard the server's POST response.
    assert!(is_deleting_session(&rt.state, "ws-clean", "ses_del"));
    rt.update(|s, tx| {
        crate::launcher::choose(s, "ses_del".into(), tx);
    });
    assert!(
        !rt.state.screen.launcher().unwrap().pending,
        "opening a session while its delete POST is in flight must be refused"
    );

    // Let the server finish deleting and confirm Rune processes the authoritative outcome.
    release.store(true, Ordering::SeqCst);
    drive_cleanup(&mut rt);
    assert!(!rt.state.blank_cleanup.is_sweeping());
    assert!(rt.state.screen.launcher().unwrap().sessions.is_empty());
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.text.as_deref() == Some("Cleaned up 1 blank session")),
        "expected cleanup toast after in-flight delete settled"
    );

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}

#[test]
fn sweep_pipelines_candidates_within_bounded_concurrency_and_delete_cap() {
    use std::sync::atomic::AtomicUsize;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    let active_deletes = Arc::new(AtomicUsize::new(0));
    let peak_deletes = Arc::new(AtomicUsize::new(0));
    let ad = active_deletes.clone();
    let pd = peak_deletes.clone();
    let server = thread::spawn(move || {
        while !stop_flag.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            let ad = ad.clone();
            let pd = pd.clone();
            thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let Ok(n) = stream.read(&mut buf) else {
                    return;
                };
                let req = String::from_utf8_lossy(&buf[..n]);
                let first = req.lines().next().unwrap_or("");
                let is_delete = first.starts_with("POST /api/workspaces/ws-clean/session-cleanup/");
                if is_delete {
                    let cur = ad.fetch_add(1, Ordering::SeqCst) + 1;
                    pd.fetch_max(cur, Ordering::SeqCst);
                    thread::sleep(Duration::from_millis(30));
                    ad.fetch_sub(1, Ordering::SeqCst);
                } else {
                    thread::sleep(Duration::from_millis(10));
                }
                let body = if is_delete {
                    json!({"deleted": true})
                } else if first.contains("/message?") || first.contains("parentID=") {
                    json!({"data": [], "cursor": {}})
                } else if first.contains("/inbox") {
                    json!({"data": []})
                } else if first.contains("/api/session/active") {
                    json!({"data": {}})
                } else if let Some(rest) =
                    first.strip_prefix("GET /workspaces/ws-clean/instance/api/session/")
                {
                    let id = rest.split_whitespace().next().unwrap_or("");
                    json!({"data": {"id": id, "projectID": "proj-1", "location": {"directory": "/repo"}, "time": {"updated": 1}}})
                } else {
                    json!({})
                };
                let text = body.to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            });
        }
    });

    let backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    let sessions: Vec<Session> = (0..12)
        .map(|i| Session {
            id: format!("ses_blank_{i}"),
            title: format!("Blank {i}"),
        })
        .collect();
    let mut rt = cleanup_runtime(backend, sessions, None);

    let started = Instant::now();
    rt.update(|s, tx| {
        assert!(open_confirm(s, None, tx));
        confirm(s, tx);
    });
    let mut peak_in_flight = 0usize;
    let mut peak_in_flight_deletes = 0usize;
    let deadline = Instant::now() + Duration::from_secs(15);
    while rt.state.blank_cleanup.is_sweeping() && Instant::now() < deadline {
        if let Some(sweep) = rt.state.blank_cleanup.sweep.as_ref() {
            peak_in_flight = peak_in_flight.max(sweep.in_flight.len());
            peak_in_flight_deletes =
                peak_in_flight_deletes.max(sweep.in_flight.iter().filter(|a| a.deleting).count());
        }
        rt.update(|s, tx| {
            let _ = strings::with_locale("en", || poll(s, tx));
        });
        settle(&mut rt);
        thread::sleep(Duration::from_millis(2));
    }
    let elapsed_ms = started.elapsed().as_millis();

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = server.join();

    assert!(!rt.state.blank_cleanup.is_sweeping());
    assert!(rt.state.screen.launcher().unwrap().sessions.is_empty());
    assert!(
        peak_in_flight > 1 && peak_in_flight <= MAX_IN_FLIGHT,
        "expected bounded concurrency in 2..={MAX_IN_FLIGHT}, got {peak_in_flight} (elapsed {elapsed_ms} ms)"
    );
    assert!(
        peak_in_flight_deletes <= MAX_IN_FLIGHT_DELETES
            && peak_deletes.load(Ordering::SeqCst) <= MAX_IN_FLIGHT_DELETES,
        "expected concurrent deletes <= {MAX_IN_FLIGHT_DELETES}, got client={peak_in_flight_deletes} server={}",
        peak_deletes.load(Ordering::SeqCst)
    );
    eprintln!(
        "bounded blank cleanup: 12 sessions in {elapsed_ms} ms (peak_in_flight={peak_in_flight}, peak_deletes={})",
        peak_deletes.load(Ordering::SeqCst)
    );
}
