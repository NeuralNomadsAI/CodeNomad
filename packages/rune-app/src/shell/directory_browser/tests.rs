mod drives_and_create;
mod focus_and_fencing;
mod navigation;

use crate::{
    State, backend::Backend, catalog::Project, gallery::shell::fixture, init, shell, strings,
    workspace,
};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime};
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

fn english(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("en", || crate::view(s, cx))
}

fn french(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("fr", || crate::view(s, cx))
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..8 {
        rt.update(|s, tx| {
            let _ = shell::poll(s, tx);
        });
        rt.frame(1.0 / 60.0);
    }
}

fn wait_until(rt: &mut Runtime<State>, predicate: impl Fn(&Runtime<State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        rt.update(|s, tx| {
            let _ = shell::poll(s, tx);
        });
        rt.frame(1.0 / 60.0);
        if predicate(rt) {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("condition not met before timeout");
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

fn decode_query_path(target: &str) -> Option<String> {
    let (_, query) = target.split_once('?')?;
    for pair in query.split('&') {
        if let Some(raw) = pair.strip_prefix("path=") {
            let mut out = Vec::new();
            let bytes = raw.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'%'
                    && i + 2 < bytes.len()
                    && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
                    && let Ok(byte) = u8::from_str_radix(hex, 16)
                {
                    out.push(byte);
                    i += 3;
                    continue;
                }
                out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
                i += 1;
            }
            return String::from_utf8(out).ok();
        }
    }
    None
}

fn spawn_filesystem_server(
    handler: impl Fn(Option<&str>) -> (u16, serde_json::Value) + Send + Sync + 'static,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let handler = Arc::new(handler);
    thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let handler = handler.clone();
            thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let Ok(n) = stream.read(&mut buf) else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let target = first_line.split_whitespace().nth(1).unwrap_or("/");
                let path = decode_query_path(target);
                let (status, body) = handler(path.as_deref());
                let json = body.to_string();
                let reason = if status == 200 { "OK" } else { "Error" };
                let response = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                    json.len()
                );
                let _ = stream.write_all(response.as_bytes());
            });
        }
    });
    format!("http://{addr}/")
}

fn state_with_backend(base: &str, view: fn(&State, &mut Cx<State>) -> El) -> Runtime<State> {
    let mut s = init();
    fixture(&mut s);
    let backend = Backend::unauthenticated(base).expect("loopback backend");
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(backend);
        l.project = Some(Project {
            id: "project-0".into(),
            path: "/work/alpha".into(),
            temporary: false,
        });
    }
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    workspace::opened(&mut s, &project);
    let mut rt = Runtime::new(s, view, (1400.0, 900.0), Env::new(false, 1.0));
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    settle(&mut rt);
    rt
}

fn fs_reply(
    current: &str,
    parent: Option<&str>,
    home: Option<&str>,
    path_kind: &str,
    entries: serde_json::Value,
) -> (u16, serde_json::Value) {
    (
        200,
        json!({
            "metadata": {
                "scope": "unrestricted",
                "currentPath": current,
                "displayPath": current,
                "parentPath": parent,
                "homePath": home,
                "pathKind": path_kind,
            },
            "entries": entries,
        }),
    )
}
