mod confirm_and_sweep;
mod errors_and_outages;
mod inflight_and_concurrency;

use super::poll;
use crate::{
    Screen, State,
    backend::Backend,
    catalog::{Project, Session},
    gallery::shell::fixture,
    init, settings,
    shell::notifications,
    strings, workspace,
};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

fn english(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("en", || crate::view(s, cx))
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..6 {
        rt.frame(1.0 / 60.0);
    }
}

fn send_key(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    let event = KeyEvent { key, mods };
    rt.key(event.clone());
    settle(rt);
    rt.key_up(event);
}

struct MockCleanupServer {
    backend: Backend,
    addr: std::net::SocketAddr,
    stop: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<String>>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Drop for MockCleanupServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl MockCleanupServer {
    fn start(handler: impl Fn(&str) -> (u16, Value) + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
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
                let first = req.lines().next().unwrap_or("").to_owned();
                seen.lock().unwrap().push(first.clone());
                let (status, body) = handler(&first);
                let payload = body.to_string();
                let resp = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        let backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        Self {
            backend,
            addr,
            stop,
            requests,
            handle: Some(handle),
        }
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

fn cleanup_runtime(
    backend: Backend,
    sessions: Vec<Session>,
    active_session: Option<&str>,
) -> Runtime<State> {
    let mut s = init();
    fixture(&mut s);
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let project = Project {
        id: "ws-clean".into(),
        path: "/repo".into(),
        temporary: false,
    };
    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend.clone());
        l.project = Some(project.clone());
        l.sessions = sessions;
    }
    workspace::opened(&mut s, &project);
    if let Some(active) = active_session {
        let bound = Backend {
            workspace: project.id.clone(),
            session: active.into(),
            ..backend.clone()
        };
        workspace::bound(&mut s, &bound);
    } else {
        s.screen = match std::mem::replace(&mut s.screen, Screen::Chat { launcher: None }) {
            Screen::Chat { launcher: Some(l) } | Screen::Launcher(l) => Screen::Launcher(l),
            other => other,
        };
    }
    settings::notification_fixture_for(
        &s,
        backend,
        json!({"settings": {
            "notificationRouting": {"sessions": {"screen": true, "history": true, "system": false}},
            "hotkeyOverrides": {"cleanup-blank-sessions": [{"key": "f8"}]}
        }}),
    );
    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(false, 1.0));
    rt.on_key = Some(crate::shell::keys);
    settle(&mut rt);
    rt
}

fn drive_cleanup(rt: &mut Runtime<State>) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        let mut active = false;
        rt.update(|s, tx| {
            let _ = strings::with_locale("en", || poll(s, tx));
            let _ = strings::with_locale("en", || notifications::poll(s, tx));
            let _ = strings::with_locale("en", || notifications::poll_app_notices(s, 1.0, tx));
            active = s.blank_cleanup.is_sweeping();
        });
        settle(rt);
        if !active {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    rt.update(|s, tx| {
        let _ = strings::with_locale("en", || notifications::poll(s, tx));
        let _ = strings::with_locale("en", || notifications::poll_app_notices(s, 1.0, tx));
    });
    settle(rt);
}
