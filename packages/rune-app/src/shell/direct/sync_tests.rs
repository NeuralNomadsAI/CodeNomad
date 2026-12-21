use super::{
    View, back_to_inbox, open_thread, poll,
    tests::{agent_msg, desktop_runtime, make_thread},
    view,
};
use crate::backend::Backend;
use codenomad_client::direct::MessageKind;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn targeted_direct_update_preserves_other_thread_read_state_and_switching_cancels_slow_fetch() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    let (a_arrived_tx, a_arrived_rx) = std::sync::mpsc::channel::<()>();
    let (release_a_tx, release_a_rx) = std::sync::mpsc::channel::<()>();
    let a_requests = Arc::new(AtomicUsize::new(0));
    let b_requests = Arc::new(AtomicUsize::new(0));
    let a_req_srv = a_requests.clone();
    let b_req_srv = b_requests.clone();

    let server = std::thread::spawn(move || {
        let release_a_rx = Arc::new(std::sync::Mutex::new(release_a_rx));
        for stream in listener.incoming().take(8) {
            let Ok(mut sock) = stream else { break };
            let a_arrived_tx = a_arrived_tx.clone();
            let release_a_rx = release_a_rx.clone();
            let a_req_srv = a_req_srv.clone();
            let b_req_srv = b_req_srv.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                if first_line.starts_with("GET /api/direct/threads/dth_a ") {
                    a_req_srv.fetch_add(1, Ordering::SeqCst);
                    let _ = a_arrived_tx.send(());
                    let _ = release_a_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(std::time::Duration::from_secs(5));
                    let body = serde_json::json!({
                        "thread": make_thread(
                            "dth_a",
                            "Thread A",
                            0,
                            vec![agent_msg(
                                "dth_a",
                                "dmsg_a1",
                                MessageKind::Update,
                                "A body",
                                vec![],
                                None,
                            )],
                        )
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else if first_line.starts_with("GET /api/direct/threads/dth_b ") {
                    b_req_srv.fetch_add(1, Ordering::SeqCst);
                    let body = serde_json::json!({
                        "thread": make_thread(
                            "dth_b",
                            "Thread B",
                            0,
                            vec![agent_msg(
                                "dth_b",
                                "dmsg_b1",
                                MessageKind::Update,
                                "B body",
                                vec![],
                                None,
                            )],
                        )
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else {
                    let body = r#"{"threads":[]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes());
                }
            });
        }
    });

    let mut rt = desktop_runtime((1100.0, 800.0));
    let backend = Backend::unauthenticated(&addr).unwrap();
    let other_backend = Backend::unauthenticated("http://127.0.0.1:4299/").unwrap();

    // 1. Targeted DirectThreadUpdated for dth_b must not clear dth_a's last_read_sent or reload dth_a,
    //    and updates tagged with another backend must be ignored completely.
    rt.update(|s, tx| {
        s.reads = crate::platform::reads::Reads::with_shared_limit(1);
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
        }
        s.shell.direct.bound = Some(backend.clone());
        s.shell.direct.opened = true;
        s.shell.direct.list_loaded = true;
        s.shell.direct.list_dirty = false;
        s.shell.direct.view = View::Thread("dth_a".into());
        s.shell
            .direct
            .last_read_sent
            .insert("dth_a".into(), "dmsg_a1".into());
        s.shell
            .direct
            .last_read_sent
            .insert("dth_b".into(), "dmsg_b1".into());

        // Cross-backend full invalidation for another server must not affect active backend.
        crate::settings::invalidate_direct_all(s, &other_backend);
        poll(s, tx);
        assert_eq!(
            s.shell
                .direct
                .last_read_sent
                .get("dth_a")
                .map(String::as_str),
            Some("dmsg_a1"),
            "updates for another backend must not clear active backend read state"
        );
        assert!(
            s.shell.direct.list_in_flight.is_none() && !s.shell.direct.list_dirty,
            "updates for another backend must not refresh active backend list"
        );

        crate::settings::invalidate_direct_thread(s, &backend, "dth_b");
        poll(s, tx);

        assert!(
            s.shell.direct.list_in_flight.is_some(),
            "targeted update for dth_b must still refresh the inbox list"
        );
        assert_eq!(
            s.shell
                .direct
                .last_read_sent
                .get("dth_a")
                .map(String::as_str),
            Some("dmsg_a1"),
            "targeted update for dth_b must preserve dth_a last_read_sent"
        );
        assert!(
            !s.shell.direct.last_read_sent.contains_key("dth_b"),
            "targeted update for dth_b must clear dth_b last_read_sent"
        );
        assert!(
            s.shell.direct.thread_dirty.is_none() && s.shell.direct.thread_in_flight.is_none(),
            "targeted update for dth_b must not reload active thread dth_a"
        );
        // Cancel the list refresh so the single shared permit is free for the next step.
        s.shell.direct.list_in_flight = None;
        s.shell.direct.list_dirty = false;
    });

    // 2. With a single shared read permit, switching from blocked dth_a to dth_b cancels dth_a
    //    and loads dth_b immediately without waiting for dth_a to finish.
    rt.update(|s, tx| {
        open_thread(s, "dth_a".into(), tx);
        poll(s, tx);
        assert_eq!(
            s.shell
                .direct
                .thread_in_flight
                .as_ref()
                .map(|f| f.thread_id.as_str()),
            Some("dth_a")
        );
    });
    a_arrived_rx
        .recv_timeout(std::time::Duration::from_secs(3))
        .expect("dth_a request should reach server and block");

    rt.update(|s, tx| {
        open_thread(s, "dth_b".into(), tx);
        poll(s, tx);
        assert_eq!(
            s.shell
                .direct
                .thread_in_flight
                .as_ref()
                .map(|f| f.thread_id.as_str()),
            Some("dth_b")
        );
    });

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let mut loaded_b = false;
    while std::time::Instant::now() < deadline && !loaded_b {
        rt.update(|s, tx| {
            poll(s, tx);
            loaded_b = s.shell.direct.details.contains_key("dth_b");
        });
        if !loaded_b {
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }
    assert!(
        loaded_b,
        "dth_b must load while dth_a is still blocked on the server"
    );
    assert_eq!(b_requests.load(Ordering::SeqCst), 1);

    // 3. Full invalidation (reconnect/overflow) clears all last_read_sent and reloads active dth_b,
    //    and returning to Inbox or closing the panel cancels in-flight thread fetches cleanly.
    rt.update(|s, tx| {
        s.shell
            .direct
            .last_read_sent
            .insert("dth_b".into(), "dmsg_b1".into());
        crate::settings::invalidate_direct_all(s, &backend);
        poll(s, tx);
        assert!(s.shell.direct.last_read_sent.is_empty());
        assert_eq!(
            s.shell
                .direct
                .thread_in_flight
                .as_ref()
                .map(|f| f.thread_id.as_str()),
            Some("dth_b")
        );
        back_to_inbox(s, tx);
        assert!(s.shell.direct.thread_in_flight.is_none());
        assert!(s.shell.direct.thread_dirty.is_none());
        assert!(s.shell.direct.thread_error.is_none());

        open_thread(s, "dth_b".into(), tx);
        poll(s, tx);
        assert!(s.shell.direct.thread_in_flight.is_some());
        view::close(s, tx);
        assert!(s.shell.direct.thread_in_flight.is_none());
        assert!(s.shell.direct.thread_error.is_none());
        s.shell.direct.list_in_flight = None;
    });

    let _ = release_a_tx.send(());
    drop(server);
}

#[test]
fn preferences_bind_preserves_other_backend_updates_and_agent_hint_respects_peer_health() {
    let mut rt = desktop_runtime((1100.0, 800.0));
    let backend_a = Backend::unauthenticated("http://127.0.0.1:9001/").unwrap();
    let backend_b = Backend::unauthenticated("http://127.0.0.1:9002/").unwrap();
    let backend_c = Backend::unauthenticated("http://127.0.0.1:9003/").unwrap();

    rt.update(|s, tx| {
        // 1. Preferences::bind from A -> C drops A's queued Direct updates while preserving B's.
        s.settings.shared.borrow_mut().bind(Some(backend_a.clone()));
        crate::settings::invalidate_direct_thread(s, &backend_a, "dth_a");
        crate::settings::invalidate_direct_thread(s, &backend_b, "dth_b");
        s.settings.shared.borrow_mut().bind(Some(backend_c.clone()));
        let a_updates = crate::settings::take_direct_updates(s, Some(&backend_a));
        assert!(
            !a_updates.full && a_updates.threads.is_empty(),
            "rebinding away from A must drop A's pending Direct updates"
        );
        let b_updates = crate::settings::take_direct_updates(s, Some(&backend_b));
        assert!(!b_updates.full);
        assert_eq!(b_updates.threads.len(), 1);
        assert!(b_updates.threads.contains("dth_b"));

        // 2. AgentHint(true) from a hidden tab does not invalidate Direct when another tab on the
        //    same backend is healthy, and does invalidate when no healthy stream exists.
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend_b.clone());
        }
        s.settings.shared.borrow_mut().bind(Some(backend_b.clone()));
        let _ = crate::settings::take_direct_updates(s, Some(&backend_b));
        crate::settings::connection_event_with_peer(
            s,
            &crate::transport::Event::AgentHint(true),
            true,
            true,
        );
        let suppressed = crate::settings::take_direct_updates(s, Some(&backend_b));
        assert!(
            !suppressed.full && suppressed.threads.is_empty(),
            "healthy same-backend peer must suppress full Direct invalidation on AgentHint(true)"
        );
        crate::settings::connection_event_with_peer(
            s,
            &crate::transport::Event::AgentHint(true),
            true,
            false,
        );
        let hint_update = crate::settings::take_direct_updates(s, Some(&backend_b));
        assert!(
            hint_update.full,
            "unhealthy backend must trigger full Direct invalidation on AgentHint(true)"
        );

        // 3. Targeted invalidation for the currently fetching thread keeps the in-flight read
        //    running and leaves thread_dirty queued for a trailing refresh.
        s.shell.direct.bound = Some(backend_b.clone());
        s.shell.direct.opened = true;
        s.shell.direct.view = View::Thread("dth_same".into());
        let (cancel_tx, cancel_rx) = codenomad_client::bounded::<()>(1);
        let (_out_tx, out_rx) = codenomad_client::bounded(1);
        let generation = s.shell.direct.generation;
        s.shell.direct.thread_in_flight = Some(super::InFlightThread {
            generation,
            thread_id: "dth_same".into(),
            rx: out_rx,
            _cancel: cancel_tx,
        });
        crate::settings::invalidate_direct_thread(s, &backend_b, "dth_same");
        poll(s, tx);
        assert!(
            !cancel_rx.is_closed(),
            "same-thread invalidation must not cancel the already in-flight read"
        );
        assert_eq!(
            s.shell.direct.thread_dirty.as_deref(),
            Some("dth_same"),
            "same-thread invalidation must queue a trailing refresh"
        );
        s.shell.direct.thread_in_flight = None;
        s.shell.direct.list_in_flight = None;
    });
}
