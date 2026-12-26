use super::super::{Host, is_favorite, poll};
use super::chat_runtime_with_sidebar;
use crate::State;
use codenomad_client::session_actions::SessionFavoritesSnapshot;
use rune::Runtime;
use std::{
    collections::HashSet,
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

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
            let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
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
            let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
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
                            let _ = rx.recv_timeout(Duration::from_secs(30));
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
        .recv_timeout(Duration::from_secs(30))
        .expect("CatalogueWatch must open /api/events");

    // Wait for CatalogueWatch's initial Opened/reconnected signal to settle and drain it so
    // step 1 exercises the initial load cleanly before live storage.stateChanged frames arrive.
    let open_deadline = Instant::now() + Duration::from_secs(30);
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
        let deadline = Instant::now() + Duration::from_secs(30);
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
        .recv_timeout(Duration::from_secs(30))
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
    let deadline = Instant::now() + Duration::from_secs(30);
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
