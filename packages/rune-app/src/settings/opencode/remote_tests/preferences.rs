//! A saved server's executable and log level: read from it and written to it alone.
use super::*;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering::SeqCst},
};
use tokio::{net::TcpListener, sync::Notify};

const CUSTOM: &str = "/custom/opencode";
const WRITE_A: &str = "/api/backends/a/api/storage/config/server";

/// Two saved servers behind the host's relay, each with its own settings document.
#[derive(Default)]
struct Remote {
    requests: Mutex<Vec<RecordedRequest>>,
    a: Mutex<Value>,
    b: Mutex<Value>,
    hold_patch: AtomicBool,
    fail_patch: AtomicBool,
    release: Notify,
}

impl Remote {
    fn document(&self, id: &str) -> &Mutex<Value> {
        if id == "a" { &self.a } else { &self.b }
    }

    fn writes(&self) -> Vec<(String, Value)> {
        let requests = self.requests.lock().unwrap();
        requests
            .iter()
            .filter(|r| r.method == "PATCH")
            .map(|r| (r.path.clone(), r.body.clone()))
            .collect()
    }

    fn validating_custom(&self) -> bool {
        let requests = self.requests.lock().unwrap();
        requests.iter().any(|r| r.body["path"] == CUSTOM)
    }

    async fn serve(&self, mut stream: tokio::net::TcpStream) {
        let Some(req) = read_http_request(&mut stream).await else {
            return;
        };
        self.requests.lock().unwrap().push(req.clone());
        let path = req.path.split('?').next().unwrap_or_default();
        let (id, route) = path
            .strip_prefix("/api/backends/")
            .and_then(|rest| rest.split_once('/'))
            .unwrap_or(("", path.trim_start_matches('/')));
        if route == "api/events" {
            let head = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";
            let _ = stream.write_all(head).await;
            let mut byte = [0u8; 1];
            while stream.read(&mut byte).await.is_ok_and(|read| read > 0) {}
            return;
        }
        let reply = match (req.method.as_str(), route) {
            ("GET", "api/meta") if !id.is_empty() => MockReply::json(
                200,
                json!({"serverId": format!("server-{id}"), "apiContract": 1}),
            )
            .with_proof(id.repeat(43)),
            ("GET", "api/opencode/update") => MockReply::json(
                200,
                json!({"state": "ready", "serviceState": "ready", "currentVersion": "2.4.2"}),
            ),
            ("GET", "api/opencode/login-start") => MockReply::json(200, json!({"state": "off"})),
            ("GET", "api/storage/config/ui") => MockReply::json(200, json!({"settings": {}})),
            ("GET", "api/storage/state/ui") => {
                MockReply::json(200, json!({"opencodeBinaries": []}))
            }
            ("GET", "api/storage/config/server") => {
                MockReply::json(200, self.document(id).lock().unwrap().clone())
            }
            ("PATCH", "api/storage/config/server") => {
                if self.hold_patch.load(SeqCst) {
                    self.release.notified().await;
                }
                if self.fail_patch.load(SeqCst) {
                    MockReply::json(502, json!({"error": "unreachable"}))
                } else {
                    let mut document = self.document(id).lock().unwrap();
                    for (key, value) in req.body.as_object().into_iter().flatten() {
                        document[key.as_str()] = value.clone();
                    }
                    MockReply::json(200, document.clone())
                }
            }
            ("POST", "api/storage/binaries/validate") => {
                if req.body["path"] == CUSTOM {
                    self.release.notified().await;
                }
                MockReply::json(200, json!({"valid": true, "version": "2.4.2"}))
            }
            _ => MockReply::json(404, json!({"error": "not_found"})),
        };
        send_http_reply(&mut stream, reply).await;
    }
}

async fn open() -> (Arc<Remote>, rune::Runtime<Harness>) {
    let remote = Arc::new(Remote {
        a: Mutex::new(json!({"logLevel": "DEBUG", "opencodeBinary": "/opt/a/opencode2"})),
        b: Mutex::new(json!({"logLevel": "ERROR", "opencodeBinary": "/opt/b/opencode2"})),
        ..Remote::default()
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = remote.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let server = server.clone();
            tokio::spawn(async move { server.serve(stream).await });
        }
    });
    let backend = Backend::connect(&format!("http://{addr}"), "")
        .await
        .unwrap();
    let prefs = seed_prefs(
        backend,
        true,
        json!([
            {"id": "a", "name": "Buildbox", "baseUrl": "http://buildbox.test"},
            {"id": "b", "name": "Oldbox", "baseUrl": "http://oldbox.test"}
        ]),
    );
    let mut rt = rune::Runtime::new(
        Harness {
            status: Status::default(),
            logging: logging::Logging::default(),
            shared: Rc::new(RefCell::new(prefs)),
            servers_support: ServersSupport::Usable,
            wake: Arc::new(|| {}),
        },
        render_harness,
        (920.0, 1600.0),
        rune::Env::new(false, 1.0),
    );
    pump_until(&mut rt, |h, _| h.status.value.is_some()).await;
    (remote, rt)
}

/// The log level and executable the page shows, from whichever preferences own them.
fn shown(h: &Harness) -> Option<(Option<usize>, Option<String>)> {
    let prefs = h.status.owner(&h.shared)?.borrow();
    Some((prefs.log_level(), prefs.opencode_binary()))
}

fn save_failed(h: &Harness) -> bool {
    h.status.owner(&h.shared).is_some_and(|owner| {
        owner.borrow().log_level_failed() == Some("settings.preferenceSaveFailed")
    })
}

/// Picks a server (`option1` is A) and waits until the page shows its own two settings.
async fn show(rt: &mut rune::Runtime<Harness>, option: &str, level: usize, binary: &str) {
    click(rt, "opencode-server-trigger");
    click(rt, option);
    let expected = Some((Some(level), Some(binary.to_owned())));
    // The executable field also waits for the separately loaded saved list.
    pump_until(rt, |h, _| {
        let editable = h
            .status
            .owner(&h.shared)
            .is_some_and(|owner| owner.borrow().opencode_binary_available());
        !h.status.is_local() && editable && shown(h) == expected
    })
    .await;
    assert!(rt.find(&format!("opencode-binary-item-{binary}")).is_some());
}

fn choose_warn(rt: &mut rune::Runtime<Harness>) {
    click(rt, "opencode-log-level-trigger");
    click(rt, "option2");
}

#[test]
fn a_held_write_for_one_server_stays_there_after_switching() {
    platform::block_on(async {
        let (remote, mut rt) = open().await;
        show(&mut rt, "option1", 0, "/opt/a/opencode2").await;
        remote.hold_patch.store(true, SeqCst);
        choose_warn(&mut rt);
        pump_until(&mut rt, |_, _| !remote.writes().is_empty()).await;

        show(&mut rt, "option2", 3, "/opt/b/opencode2").await;
        assert!(rt.find("opencode-binary-item-/opt/a/opencode2").is_none());
        remote.release.notify_one();
        // The hidden server's write settles, then Settings lets its preferences go.
        pump_until(&mut rt, |h, _| {
            let mut home = h.shared.borrow_mut();
            home.poll_destinations();
            home.destinations().count() == 1
        })
        .await;
        assert_eq!(
            shown(&rt.state),
            Some((Some(3), Some("/opt/b/opencode2".into())))
        );
        assert_eq!(
            remote.writes(),
            [(WRITE_A.to_owned(), json!({"logLevel": "WARN"}))]
        );

        show(&mut rt, "option1", 2, "/opt/a/opencode2").await;
    });
}

#[test]
fn a_late_validation_for_one_server_selects_nothing_on_another() {
    platform::block_on(async {
        let (remote, mut rt) = open().await;
        show(&mut rt, "option1", 0, "/opt/a/opencode2").await;
        click(&mut rt, "opencode-binary-other");
        for _ in 0..30 {
            rt.frame(0.02);
        }
        click(&mut rt, "opencode-binary-path");
        rt.paste(CUSTOM);
        rt.frame(0.02);
        click(&mut rt, "opencode-binary-add");
        pump_until(&mut rt, |_, _| remote.validating_custom()).await;

        show(&mut rt, "option2", 3, "/opt/b/opencode2").await;
        remote.release.notify_one();
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            pump_until(&mut rt, |_, _| true).await;
        }
        let custom = format!("opencode-binary-item-{CUSTOM}");
        assert_eq!(
            shown(&rt.state),
            Some((Some(3), Some("/opt/b/opencode2".into())))
        );
        assert!(rt.find(&custom).is_none());

        show(&mut rt, "option1", 0, "/opt/a/opencode2").await;
        assert!(rt.find(&custom).is_none());
        assert!(remote.writes().is_empty());
    });
}

#[test]
fn a_write_lost_to_a_disconnect_is_not_resent_and_the_server_is_read_again() {
    platform::block_on(async {
        let (remote, mut rt) = open().await;
        show(&mut rt, "option1", 0, "/opt/a/opencode2").await;
        remote.fail_patch.store(true, SeqCst);
        choose_warn(&mut rt);
        pump_until(&mut rt, |h, _| save_failed(h)).await;

        show(&mut rt, "option2", 3, "/opt/b/opencode2").await;
        assert!(!save_failed(&rt.state));
        *remote.a.lock().unwrap() = json!({"logLevel": "INFO", "opencodeBinary": "/opt/a/next"});
        show(&mut rt, "option1", 1, "/opt/a/next").await;
        assert_eq!(
            remote.writes(),
            [(WRITE_A.to_owned(), json!({"logLevel": "WARN"}))]
        );
    });
}
