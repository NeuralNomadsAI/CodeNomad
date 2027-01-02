use super::super::poll;
use super::chat_runtime_with_sidebar;
use crate::{State, backend::Backend, workspace};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

#[test]
fn a_quota_wait_notice_leaves_with_the_watch_that_announced_it() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}/", listener.local_addr().unwrap());
    thread::spawn(move || {
        let mut open = Vec::new();
        for mut stream in listener.incoming().flatten() {
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            if request.starts_with(b"GET /api/events") {
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: {\"type\":\"storage.stateChanged\",\"owner\":\"quotaWaits\",\"value\":{\"first\":{\"at\":7,\"integration\":\"openai\"}}}\n\n",
                );
                open.push(stream);
            }
        }
    });

    let mut rt = chat_runtime_with_sidebar(&addr);
    let project = rt.state.screen.launcher().unwrap().project.clone().unwrap();
    let backend = Backend {
        workspace: project.id,
        session: "first".into(),
        ..Backend::unauthenticated(&addr).unwrap()
    };
    let (watch, task) =
        codenomad_client::stream::CatalogueWatch::new(backend.clone(), rt.state.wake.clone());
    crate::platform::spawn(task);
    rt.update(|s, _| {
        let _ = workspace::bound(s, &backend);
        s.screen.launcher_mut().unwrap().catalogue_watch = Some(watch);
    });
    let shown = |s: &State| s.shell.retry_notice(s).is_some();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !shown(&rt.state) {
        assert!(Instant::now() < deadline, "no notice");
        rt.update(|s, tx| {
            let _ = poll(s, tx);
        });
        thread::sleep(Duration::from_millis(5));
    }

    // What every change of server does with the watch.
    rt.update(|s, _| s.screen.launcher_mut().unwrap().catalogue_watch = None);
    assert!(!shown(&rt.state));
}

#[test]
fn a_cancellation_the_server_refuses_says_so() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}/", listener.local_addr().unwrap());
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            if request.starts_with(b"DELETE /api/quota-waits/first") {
                let _ = stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        }
    });

    let mut rt = chat_runtime_with_sidebar(&addr);
    rt.update(|s, _| super::super::cancel_quota_wait(s, "first"));
    let deadline = Instant::now() + Duration::from_secs(10);
    while rt.state.notifications.queued_messages().is_empty() {
        assert!(Instant::now() < deadline, "the failure is silent");
        rt.update(|s, tx| {
            let _ = poll(s, tx);
        });
        thread::sleep(Duration::from_millis(5));
    }
}
