use super::super::super::{Tab, Ui, Workspace};
use crate::{
    backend::Backend,
    catalog::Project,
    workspace::{self, Snapshot},
};
use codenomad_client::stream::CatalogueWatch;
use rune_theme_codenomad::tabs::Status as TabStatus;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

#[test]
fn background_server_watch_clears_hidden_tab_child_status_without_switching() {
    let listener_a = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr_a = listener_a.local_addr().unwrap();
    let listener_b = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr_b = listener_b.local_addr().unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let child_done = Arc::new(AtomicBool::new(false));
    let (sse_b_ready_tx, sse_b_ready_rx) = mpsc::channel::<()>();
    let (push_b_tx, push_b_rx) = mpsc::channel::<()>();
    let (close_a_tx, close_a_rx) = mpsc::channel::<()>();
    let (close_b_tx, close_b_rx) = mpsc::channel::<()>();

    let stop_a = stop.clone();
    let server_a = std::thread::spawn(move || {
        let mut close_a_rx = Some(close_a_rx);
        for stream in listener_a.incoming().flatten() {
            if stop_a.load(Ordering::SeqCst) {
                break;
            }
            let mut stream = stream;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            if n == 0 {
                continue;
            }
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("");
            if path.starts_with("/api/events") {
                let close_rx = close_a_rx.take();
                std::thread::spawn(move || {
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\n",
                    );
                    let _ = stream.flush();
                    if let Some(rx) = close_rx {
                        let _ = rx.recv();
                    }
                });
                continue;
            }
            let body = if path.contains("/api/session/active") {
                r#"{"data":{},"paginated":true}"#
            } else {
                r#"{"data":[]}"#
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let stop_b = stop.clone();
    let child_done_b = child_done.clone();
    let server_b = std::thread::spawn(move || {
        let mut sse_b_ready_tx = Some(sse_b_ready_tx);
        let mut push_b_rx = Some(push_b_rx);
        let mut close_b_rx = Some(close_b_rx);
        for stream in listener_b.incoming().flatten() {
            if stop_b.load(Ordering::SeqCst) {
                break;
            }
            let mut stream = stream;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            if n == 0 {
                continue;
            }
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("");
            if path.starts_with("/api/events") {
                let ready = sse_b_ready_tx.take();
                let push = push_b_rx.take();
                let close = close_b_rx.take();
                std::thread::spawn(move || {
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\n",
                    );
                    let _ = stream.write_all(
                        b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"ws_b\",\"status\":\"connected\"}\n\n",
                    );
                    let _ = stream.flush();
                    if let Some(tx) = ready {
                        let _ = tx.send(());
                    }
                    if let Some(rx) = push
                        && rx.recv().is_ok()
                    {
                        let _ = stream.write_all(
                            b"data: {\"type\":\"instance.event\",\"instanceId\":\"ws_b\",\"event\":{\"type\":\"session.execution.succeeded\",\"id\":\"evt-child-done\",\"data\":{\"sessionID\":\"ses_child\"}}}\n\n",
                        );
                        let _ = stream.flush();
                    }
                    if let Some(rx) = close {
                        let _ = rx.recv();
                    }
                });
                continue;
            }
            let body = if path.contains("/api/session/active") {
                if child_done_b.load(Ordering::SeqCst) {
                    r#"{"data":{},"paginated":true}"#
                } else {
                    r#"{"data":{"ses_child":{}},"paginated":true}"#
                }
            } else if path.contains("/session/ses_child") {
                r#"{"data":{"id":"ses_child","parentID":"ses_parent","title":"Explore","location":{"directory":"/repo-b"}}}"#
            } else {
                r#"{"data":[]}"#
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let backend_a = Backend::unauthenticated(&format!("http://{addr_a}/")).unwrap();
    let backend_b = Backend::unauthenticated(&format!("http://{addr_b}/")).unwrap();
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let (watch_a, task_a) = CatalogueWatch::new(backend_a.clone(), state.wake.clone());
    crate::platform::spawn(task_a);
    if let Some(l) = state.screen.launcher_mut() {
        l.connection = Some(backend_a.clone());
        l.catalogue_watch = Some(watch_a);
    }

    let mut ui = Ui::new();
    ui.fixture_hydrate(Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![
            Tab::Workspace(Workspace {
                backend_id: None,
                server_id: None,
                folder: "/repo-a".into(),
                project_name: None,
                temporary: false,
                occurrence: 0,
                workspace_id: Some("ws_a".into()),
                active_session_id: Some("ses_a".into()),
                drafts: Default::default(),
                attachment_drafts: Default::default(),
                attachment_parts: Default::default(),
                view: Default::default(),
            }),
            Tab::Workspace(Workspace {
                backend_id: None,
                server_id: None,
                folder: "/repo-b".into(),
                project_name: None,
                temporary: false,
                occurrence: 0,
                workspace_id: Some("ws_b".into()),
                active_session_id: Some("ses_parent".into()),
                drafts: Default::default(),
                attachment_drafts: Default::default(),
                attachment_parts: Default::default(),
                view: Default::default(),
            }),
        ],
        active: Some(0),
    });
    ui.fixture_ready();
    ui.entries[0].project = Some(Project {
        id: "ws_a".into(),
        path: "/repo-a".into(),
        temporary: false,
    });
    ui.entries[0].binding = Some(backend_a.clone());
    ui.entries[1].project = Some(Project {
        id: "ws_b".into(),
        path: "/repo-b".into(),
        temporary: false,
    });
    ui.entries[1].binding = Some(backend_b.clone());
    ui.entries[1]
        .idle_markers
        .observe_working("ses_child", Some(Some("ses_parent")), 1.0, true);
    state.workspace = Some(ui);

    let mut rt = rune::Runtime::new(
        state,
        |s, cx| crate::shell::tab_strip::strip(s, cx.touch_controls(), false),
        (800.0, 80.0),
        rune::Env::new(false, 1.0),
    );
    rt.poll = Some(workspace::poll);

    // First frame while Tab A (Server A) is active spawns the background watch for Server B.
    rt.frame(1.0);
    assert_eq!(
        rt.state
            .workspace
            .as_ref()
            .unwrap()
            .background_watches
            .len(),
        1,
        "non-active server with an open tab must get one background CatalogueWatch"
    );
    sse_b_ready_rx
        .recv_timeout(Duration::from_secs(30))
        .expect("background CatalogueWatch for Server B must connect to /api/events");

    let mut clock = 1.0;
    let settle_deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < settle_deadline {
        rt.frame(clock);
        clock += 0.01;
        let ws = rt.state.workspace.as_ref().unwrap();
        if ws.entries[1].idle_markers.watch_id > 0
            && ws.entries[1].idle_markers.watch_generation == 1
            && !ws.entries[1].idle_markers.active_hydration_needed
            && ws.entries[1].idle_markers.active_hydration.is_none()
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        !rt.state.workspace.as_ref().unwrap().entries[1]
            .idle_markers
            .active_hydration_needed,
        "the background watch must finish reading Server B's active sessions"
    );
    assert!(
        matches!(
            workspace::tab_strip_projection(&rt.state).unwrap().tabs[1].status,
            Some(TabStatus::Working)
        ),
        "hidden Tab B must show Working while its child session runs"
    );

    // Child finishes on Server B while Tab A stays active (no tab switch).
    child_done.store(true, Ordering::SeqCst);
    let _ = push_b_tx.send(());
    let done_deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < done_deadline {
        rt.frame(clock);
        clock += 0.01;
        if !rt.state.workspace.as_ref().unwrap().entries[1]
            .idle_markers
            .is_working("ses_child")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active,
        0,
        "Tab A must remain active throughout the test"
    );
    assert!(
        !rt.state.workspace.as_ref().unwrap().entries[1]
            .idle_markers
            .is_working("ses_child"),
        "background CatalogueWatch must clear hidden Tab B's child Working marker without switching"
    );
    assert!(
        matches!(
            workspace::tab_strip_projection(&rt.state).unwrap().tabs[1].status,
            Some(TabStatus::Idle)
        ),
        "hidden Tab B's tab icon must transition from Working to Idle without switching tabs"
    );

    // Removing the last tab on Server B drops its background watch.
    rt.state.workspace.as_mut().unwrap().entries.remove(1);
    rt.frame(clock);
    assert_eq!(
        rt.state
            .workspace
            .as_ref()
            .unwrap()
            .background_watches
            .len(),
        0,
        "closing the last tab on a background server must remove its CatalogueWatch"
    );

    if let Some(l) = rt.state.screen.launcher_mut() {
        l.catalogue_watch = None;
    }
    let _ = close_a_tx.send(());
    let _ = close_b_tx.send(());
    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr_a);
    let _ = TcpStream::connect(addr_b);
    let _ = server_a.join();
    let _ = server_b.join();
}
