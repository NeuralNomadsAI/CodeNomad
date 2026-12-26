mod menu_and_recents;
mod saved_server;
mod sidecars;

use crate::{
    State, backend::Backend, catalog::Project, gallery::shell::fixture, init, platform, shell,
    strings, workspace,
};
use codenomad_client::bounded;
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

fn english(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("en", || crate::view(s, cx))
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..8 {
        rt.update(|s, tx| {
            let _ = shell::poll(s, tx);
        });
        rt.frame(1.0 / 60.0);
    }
}

fn send_key(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    let event = KeyEvent { key, mods };
    rt.key(event.clone());
    settle(rt);
    rt.key_up(event);
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing key: {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn attested_backend(capabilities_json: &'static str) -> Backend {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 2048];
            let Ok(n) = stream.read(&mut buf) else {
                continue;
            };
            if n == 0 {
                continue;
            }
            if buf[..n].starts_with(b"GET /api/events") {
                thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n: ready\n\n",
                    );
                    let _ = stream.read(&mut [0]);
                });
                continue;
            }
            let body = if buf[..n].starts_with(b"GET /api/sidecars ") {
                r#"{"sidecars":[{"id":"docs","name":"Docs","port":3000,"insecure":false,"prefixMode":"strip","status":"running"},{"id":"paused","name":"Paused","port":4000,"insecure":false,"prefixMode":"strip","status":"stopped"}]}"#.to_owned()
            } else if buf[..n].starts_with(b"GET /api/storage/config/ui") {
                r#"{"settings":{"locale":"en"}}"#.to_owned()
            } else if buf[..n].starts_with(b"GET /api/storage/state/ui") {
                "{}".to_owned()
            } else {
                format!(
                    r#"{{"serverId":"srv-launcher","apiContract":1,"localRequest":true,"capabilities":{capabilities_json}}}"#
                )
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    let attest = backend.clone();
    let (tx, rx) = bounded(1);
    platform::spawn(async move {
        let _ = tx.try_send(attest.attest_server().await.is_ok());
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(ok) = rx.try_recv() {
            assert!(ok, "mock server attestation failed");
            break;
        }
        assert!(Instant::now() < deadline, "timed out attesting mock server");
        thread::sleep(Duration::from_millis(5));
    }
    backend
}

fn workspace_runtime(with_temporary_capability: bool) -> Runtime<State> {
    let mut s = init();
    fixture(&mut s);
    let backend = if with_temporary_capability {
        attested_backend(r#"["temporary-workspaces"]"#)
    } else {
        Backend::unauthenticated("http://127.0.0.1:9/").unwrap()
    };
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(backend);
        l.project = Some(Project {
            id: "project-0".into(),
            path: "/repos/alpha".into(),
            temporary: false,
        });
        l.projects = vec![
            Project {
                id: "project-0".into(),
                path: "/repos/alpha".into(),
                temporary: false,
            },
            Project {
                id: "project-1".into(),
                path: "/repos/beta".into(),
                temporary: false,
            },
            Project {
                id: "project-2".into(),
                path: "/repos/gamma".into(),
                temporary: false,
            },
            Project {
                id: "project-server-only".into(),
                path: "/repos/unregistered-server-only".into(),
                temporary: false,
            },
            Project {
                id: "project-tmp".into(),
                path: "/tmp/temp-session".into(),
                temporary: true,
            },
        ];
    }
    crate::settings::fixture_state(
        &mut s,
        serde_json::json!({
            "locale": "en",
            "recentFolders": [
                { "path": "/repos/gamma", "lastAccessed": 1_700_000_000_000u64 },
                { "path": "/tmp/temp-session", "lastAccessed": 1_700_000_000_001u64 }
            ]
        }),
    );
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let alpha = s.screen.launcher().unwrap().project.clone().unwrap();
    workspace::opened(&mut s, &alpha);
    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(false, 1.0));
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    // Add a second open tab for /repos/beta and switch back to tab 0 (/repos/alpha).
    rt.update(|s, tx| {
        workspace::new_tab(s, tx);
        let beta = Project {
            id: "project-1".into(),
            path: "/repos/beta".into(),
            temporary: false,
        };
        if let Some(l) = s.screen.launcher_mut() {
            l.project = Some(beta.clone());
        }
        workspace::opened(s, &beta);
        workspace::select_index(s, 0, tx);
    });
    settle(&mut rt);
    rt
}
