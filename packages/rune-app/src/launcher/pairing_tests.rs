use super::*;
use crate::strings::{t, with_locale};
use rune::{Env, Runtime};
use std::{
    io::{Read, Write},
    net::TcpListener,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempStoreDir(PathBuf);

impl TempStoreDir {
    fn new() -> Self {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("cn-rune-pairing-e2e-{}-{seq}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempStoreDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn pin_mismatch_keeps_the_native_saved_pairing() {
    let store = TempStoreDir::new();
    let mut launcher = Launcher::new(std::sync::Arc::new(|| {}));
    launcher.pairing_store_dir = Some(store.0.clone());
    let pairing = crate::platform::paired_device::SavedPairing::new(
        "https://lan.example".into(),
        "saved-fixture-token".into(),
        Some("ab".repeat(32).try_into().unwrap()),
    )
    .unwrap();
    crate::platform::paired_device::save_in(&store.0, &pairing).unwrap();
    launcher.saved_pairing_origin = Some(pairing.server_origin.clone());

    assert_eq!(
        launcher.paired_authentication_error(true),
        "remoteBrowse.tlsPinMismatch"
    );
    assert_eq!(
        crate::platform::paired_device::load_in(&store.0),
        Some(pairing.clone())
    );
    assert_eq!(
        launcher.saved_pairing_origin.as_deref(),
        Some(pairing.server_origin.as_str())
    );

    assert_eq!(
        launcher.paired_authentication_error(false),
        "remoteBrowse.pairingExpired"
    );
    assert!(crate::platform::paired_device::load_in(&store.0).is_none());
}

#[test]
fn cold_request_access_uses_the_saved_origin_pin_and_stops_after_mismatch() {
    let store = TempStoreDir::new();
    let mut launcher = Launcher::fixture();
    launcher.pairing_store_dir = Some(store.0.clone());
    let origin = "https://lan.example";
    let saved = crate::platform::paired_device::SavedPairing::new(
        origin.into(),
        "saved-fixture-token".into(),
        Some("ab".repeat(32).try_into().unwrap()),
    )
    .unwrap();
    crate::platform::paired_device::save_in(&store.0, &saved).unwrap();
    launcher.saved_pairing_origin = Some(origin.into());
    launcher.address = TextEdit::new(origin);
    assert!(launcher.connection.is_none());
    assert!(access_request::available(&launcher));
    assert_eq!(
        access_request::pin_for_origin(origin, Some(&store.0), None),
        saved.tls_pin
    );
    assert_eq!(
        access_request::pin_for_origin("https://other.example", Some(&store.0), None),
        None
    );

    assert_eq!(
        launcher.paired_authentication_error(true),
        "remoteBrowse.tlsPinMismatch"
    );
    launcher.error = None;
    assert!(!access_request::available(&launcher));
    launcher.address = TextEdit::new("https://other.example");
    assert!(access_request::available(&launcher));
    launcher.address = TextEdit::new(origin);
    assert!(!access_request::available(&launcher));
}

#[derive(Clone, Debug)]
struct RecordedRequest {
    method: String,
    path: String,
    origin: Option<String>,
    cookie: Option<String>,
    body: String,
}

const DROP_BEFORE_HEADERS: &str = "";
const DROP_DURING_BODY: &str = "drop during body";

struct MockServer {
    base: String,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MockServer {
    fn start(
        handler: impl Fn(&RecordedRequest) -> (&'static str, Vec<(String, String)>, String)
        + Send
        + Sync
        + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let req_log = requests.clone();
        let stop_flag = stop.clone();
        let handler = Arc::new(handler);

        let handle = std::thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let Some(req) = read_http_request(&mut stream) else {
                            continue;
                        };
                        req_log.lock().unwrap().push(req.clone());
                        let (status, extra_headers, body) = handler(&req);
                        if status == DROP_BEFORE_HEADERS {
                            continue;
                        }
                        let (status, length) = if status == DROP_DURING_BODY {
                            ("200 OK", body.len() + 1)
                        } else {
                            (status, body.len())
                        };
                        let mut response =
                            format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\n");
                        for (name, value) in extra_headers {
                            response.push_str(&format!("{name}: {value}\r\n"));
                        }
                        response.push_str(&format!(
                            "Content-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                        ));
                        let _ = stream.write_all(response.as_bytes());
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            base: format!("http://{addr}/"),
            requests,
            stop,
            handle: Some(handle),
        }
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn read_http_request(stream: &mut std::net::TcpStream) -> Option<RecordedRequest> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let mut header_end = None;
    let mut content_length = 0usize;
    loop {
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
        if header_end.is_none()
            && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
        {
            header_end = Some(pos + 4);
            let head = String::from_utf8_lossy(&raw[..pos]);
            for line in head.lines().skip(1) {
                if let Some((k, v)) = line.split_once(':')
                    && k.trim().eq_ignore_ascii_case("content-length")
                {
                    content_length = v.trim().parse().unwrap_or(0);
                }
            }
        }
        if let Some(end) = header_end
            && raw.len() >= end + content_length
        {
            break;
        }
    }
    let end = header_end?;
    let head = String::from_utf8_lossy(&raw[..end - 4]);
    let mut lines = head.lines();
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_owned();
    let path = parts.next()?.to_owned();
    let mut origin = None;
    let mut cookie = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim();
            let v = v.trim();
            if k.eq_ignore_ascii_case("origin") {
                origin = Some(v.to_owned());
            } else if k.eq_ignore_ascii_case("cookie") {
                cookie = Some(v.to_owned());
            }
        }
    }
    let body =
        String::from_utf8_lossy(&raw[end..(end + content_length).min(raw.len())]).into_owned();
    Some(RecordedRequest {
        method,
        path,
        origin,
        cookie,
        body,
    })
}

fn pump_until(rt: &mut Runtime<State>, predicate: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        rt.frame(0.016);
        if predicate(&rt.state) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let diag = rt.state.screen.launcher().map(|l| {
        format!(
            "connected={}, pending={}, auth_req={}, pw_req={}, error={:?}, addr={:?}",
            l.connection.is_some(),
            l.pending,
            l.authentication_required,
            l.password_required,
            l.error,
            l.address.text
        )
    });
    panic!("timed out waiting for launcher state transition ({diag:?})");
}

fn click_key(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing key {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
}

fn pair_with_invalid_inventory(store: &TempStoreDir, status: &'static str) -> String {
    pair_with_inventory_response(store, status, "{}")
}

fn pair_with_inventory_response(
    store: &TempStoreDir,
    status: &'static str,
    body: &'static str,
) -> String {
    let server = MockServer::start(move |r| match r.path.as_str() {
        "/api/remote-control/pair" => (
            "200 OK",
            vec![(
                "Set-Cookie".into(),
                "__Host-codenomad_device=fixture_device; Path=/; Secure; HttpOnly".into(),
            )],
            "{}".into(),
        ),
        "/api/meta" => (
            "200 OK",
            vec![],
            r#"{"serverId":"srv-pair","apiContract":1,"capabilities":[]}"#.into(),
        ),
        "/api/workspaces" => (status, vec![], body.into()),
        _ => ("404 Not Found", vec![], "{}".into()),
    });
    let link = codenomad_client::pairing::parse_pairing_link(
        "https://studio.example/remote-pair#fixture_pairing_code",
    )
    .unwrap();
    crate::platform::block_on(async {
        let paired = Backend::pair_loopback(&link, &server.base).await.unwrap();
        connection::finish_pairing(paired, Some("srv-pair".into()), Some(store.0.clone()))
            .await
            .unwrap();
    });
    assert!(
        server
            .requests()
            .iter()
            .any(|r| r.method == "GET" && r.path == "/api/workspaces")
    );
    link.origin
}

#[test]
fn debug_shell_sources_attested_pairing_survives_inventory_503() {
    let store = TempStoreDir::new();
    let origin = pair_with_invalid_inventory(&store, "503 Service Unavailable");
    assert!(
        crate::platform::paired_device::load_in(&store.0)
            .is_some_and(|saved| saved.server_origin == origin),
        "an attested pairing must survive a transient inventory failure"
    );
}

#[test]
fn convergence_attested_pairing_survives_inventory_disconnect() {
    let store = TempStoreDir::new();
    let origin = pair_with_invalid_inventory(&store, DROP_BEFORE_HEADERS);
    assert!(
        crate::platform::paired_device::load_in(&store.0)
            .is_some_and(|saved| saved.server_origin == origin)
    );
}

#[test]
fn final_window_attested_pairing_survives_truncated_inventory_body() {
    let store = TempStoreDir::new();
    let origin = pair_with_inventory_response(&store, DROP_DURING_BODY, "[");
    assert!(
        crate::platform::paired_device::load_in(&store.0)
            .is_some_and(|saved| saved.server_origin == origin)
    );
}

#[test]
fn final_window_complete_malformed_inventory_does_not_save_pairing() {
    let store = TempStoreDir::new();
    pair_with_inventory_response(&store, "200 OK", "[");
    assert!(crate::platform::paired_device::load_in(&store.0).is_none());
}

#[test]
fn convergence_refused_inventory_does_not_save_pairing() {
    for status in ["401 Unauthorized", "403 Forbidden"] {
        let store = TempStoreDir::new();
        pair_with_invalid_inventory(&store, status);
        assert!(crate::platform::paired_device::load_in(&store.0).is_none());
    }
}

#[test]
fn review_window_invalid_inventory_preserves_previous_pairing() {
    use crate::platform::paired_device::{SavedPairing, load_in, save_in};
    let store = TempStoreDir::new();
    let previous = SavedPairing::new(
        "https://lan.example".into(),
        "saved-fixture-token".into(),
        Some("ab".repeat(32).try_into().unwrap()),
    )
    .unwrap();
    save_in(&store.0, &previous).unwrap();
    pair_with_invalid_inventory(&store, "200 OK");
    assert_eq!(load_in(&store.0), Some(previous));
}

#[test]
fn debug_shell_sources_host_sidecar_without_content_cannot_open() {
    let meta = serde_json::json!({
        "serverId":"srv-direct","apiContract":1,"capabilities":["sidecars","device-tabs"],
        "localRequest":false,"sidecarsAllowed":false
    });
    let allowed = Arc::new(AtomicBool::new(false));
    let flag = allowed.clone();
    let body = meta.clone();
    let server = MockServer::start(move |r| match r.path.as_str() {
        "/api/meta" => {
            let mut response = body.clone();
            response["sidecarsAllowed"] = flag.load(Ordering::SeqCst).into();
            ("200 OK", vec![], response.to_string())
        }
        _ => ("404 Not Found", vec![], "{}".into()),
    });
    let backend = Backend::connect_with_device_cookie_for_loopback_test(
        &server.base,
        "https://studio.example",
        "fixture_device",
    )
    .unwrap();
    let mut l = Launcher::fixture();
    l.server_id = Some(crate::platform::block_on(backend.attest_server()).unwrap());
    l.connection = Some(backend.clone());
    l.connection_generation = 1;
    l.version_meta = VersionMeta::from_json(&meta);
    let mut s = crate::init();
    let mut ui = crate::workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    s.screen = crate::Screen::Launcher(Box::new(l));
    crate::settings::fixture_backend(&mut s, backend);
    crate::settings::fixture_settings(&s, serde_json::json!({}));
    let row_id = super::device_tabs::key("", "srv-direct", "docs", true);
    let row_key = format!("device-recent-{row_id}");
    let open_key = format!("device-open-{row_id}");
    crate::settings::fixture_state(
        &mut s,
        serde_json::from_str(&format!(
            r#"{{"deviceTabs":{{"mobile":{{"rows":{{"{row_id}":{{"key":"{row_id}","profile":"","server":"srv-direct","path":"docs","sidecar":true,"name":"Docs","time":4001}}}}}}}}}}"#
        ))
        .unwrap(),
    );
    let docs = codenomad_client::sidecars::parse_sidecar(&serde_json::json!({
        "id":"docs","kind":"port","name":"Docs","port":4100,
        "insecure":true,"prefixMode":"strip","status":"running"
    }))
    .unwrap();
    crate::settings::seed_sidecars_for_test(&mut s, vec![docs]);
    let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
    rt.frame(0.0);
    rt.frame(0.02);
    let assert_refused = |rt: &mut Runtime<State>, key: &str| {
        click_key(rt, key);
        assert!(
            crate::workspace::active_sidecar_tab_key(&rt.state).is_none(),
            "{key}"
        );
    };
    assert!(rt.find(&row_key).is_some());
    assert_refused(&mut rt, &row_key);

    // Content access can be revoked while the SideCar remains open in another tab.
    rt.poll = Some(|s, _, _| meta::poll(s));
    let refresh = |rt: &mut Runtime<State>, grant: bool| {
        allowed.store(grant, Ordering::SeqCst);
        meta::invalidate_sidecar_access(&mut rt.state);
        pump_until(rt, |s| {
            let meta = s.screen.launcher().unwrap().version_meta.as_ref();
            meta.is_some_and(|meta| meta.sidecars_allowed == grant)
        });
    };
    refresh(&mut rt, true);
    click_key(&mut rt, &row_key);
    assert!(crate::workspace::active_sidecar_tab_key(&rt.state).is_some());
    rt.update(crate::workspace::new_tab);
    // Both controls were rendered while allowed. Re-check the grant on dispatch,
    // even before the next metadata poll can replace those controls.
    rt.poll = None;
    rt.frame(0.02);
    fn disabled(node: &serde_json::Value, key: &str) -> bool {
        (node["key"] == key
            && node["states"]
                .as_array()
                .is_some_and(|s| s.iter().any(|st| st == "disabled")))
            || node["children"]
                .as_array()
                .is_some_and(|c| c.iter().any(|child| disabled(child, key)))
    }
    meta::invalidate_sidecar_access(&mut rt.state);
    for key in [open_key.as_str(), row_key.as_str()] {
        assert_refused(&mut rt, key);
    }
    rt.poll = Some(|s, _, _| meta::poll(s));
    refresh(&mut rt, false);
    let tree = rt.accessibility_json();
    for key in [row_key.as_str(), open_key.as_str()] {
        assert_refused(&mut rt, key);
        assert!(disabled(&tree, key), "{key} must report disabled");
    }
    click_key(&mut rt, &format!("device-actions-{row_id}:trigger"));
    click_key(&mut rt, &format!("device-actions-{row_id}:item:remove"));
    rt.update(|s, tx| _ = rune_theme_codenomad::action_menu::poll(s, recent_menu_state, tx));
    rt.frame(0.02);
    assert!(rt.find(&row_key).is_none());
    assert!(crate::workspace::open_tab_for_host_sidecar(&rt.state, "docs").is_some());
    assert!(
        crate::settings::sidecars_snapshot(&rt.state)
            .iter()
            .any(|sc| sc.id == "docs")
    );
}

#[test]
fn debug_shell_sources_failed_approval_keeps_pairing_field() {
    let server = MockServer::start(|r| {
        if r.path.ends_with("/connect") {
            (
                "409 Conflict",
                vec![],
                r#"{"error":"needs_credentials"}"#.into(),
            )
        } else {
            ("404 Not Found", vec![], "{}".into())
        }
    });
    let mut s = crate::init();
    let mut l = Launcher::fixture();
    l.connection = Some(Backend::unauthenticated(&server.base).unwrap());
    l.server_id = Some("home".into());
    l.version_meta = Some(VersionMeta::fixture_local_servers());
    l.pairing_loopback_base = Some(server.base.clone());
    s.screen = crate::Screen::Launcher(Box::new(l));
    let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
    rt.poll = Some(|s, _, tx| super::poll(s, tx));
    let profile = serde_json::from_value(serde_json::json!({
        "id":"srv-studio","name":"Studio","baseUrl":"https://studio.example"
    }))
    .unwrap();
    rt.update(|s, tx| {
        assert!(saved_server::select(s, profile, true, tx));
    });
    pump_until(&mut rt, |s| !s.screen.launcher().unwrap().pending);
    assert!(rt.find("saved-server-pairing").is_some());
    click_key(&mut rt, "saved-server-request-device-access");
    pump_until(&mut rt, |s| !s.screen.launcher().unwrap().pending);
    assert_eq!(
        rt.state.screen.launcher().unwrap().error,
        Some("remoteBrowse.pairingUnavailable")
    );
    assert!(rt.find("saved-server-pairing").is_some());
}

#[test]
fn connect_form_hides_password_on_android_and_for_pairing_links() {
    // Android default: empty field -> no password field imposed.
    assert!(!show_password_field("", "", false, false, false, true));
    // Android with pairing link -> no password field.
    assert!(!show_password_field(
        "https://codenomad-abc.opentunnel.xyz/remote-pair#secret",
        "",
        false,
        false,
        false,
        true
    ));
    // Android after 401 from password server -> reveals password field.
    assert!(show_password_field(
        "http://192.168.1.20:9898/",
        "",
        false,
        true,
        false,
        true
    ));
    // Android replaces address with pairing link -> hides password field again.
    assert!(!show_password_field(
        "https://codenomad-abc.opentunnel.xyz/remote-pair#secret",
        "",
        false,
        true,
        false,
        true
    ));
    // Android clears address -> hides password field again.
    assert!(!show_password_field("", "", false, true, false, true));

    // Desktop default keeps password field for direct servers, hides it for pairing links.
    assert!(show_password_field(
        "http://127.0.0.1:3000/",
        "",
        false,
        false,
        false,
        false
    ));
    assert!(!show_password_field(
        "https://codenomad-abc.opentunnel.xyz/remote-pair#secret",
        "",
        false,
        false,
        false,
        false
    ));
    // Re-authenticating a revoked paired session never asks for a password on any platform.
    assert!(!show_password_field(
        "https://codenomad-abc.opentunnel.xyz",
        "",
        true,
        false,
        true,
        false
    ));
    assert!(!show_password_field(
        "https://codenomad-abc.opentunnel.xyz",
        "",
        true,
        false,
        true,
        true
    ));
    // Re-authenticating a password/local session keeps the password field.
    assert!(show_password_field(
        "http://127.0.0.1:3000/",
        "",
        true,
        false,
        false,
        true
    ));
}

#[test]
fn connect_form_uses_server_address_or_link_label_in_en_and_fr() {
    for (loc, expected) in [
        ("en", "Server address or link"),
        ("fr", "Adresse ou lien du serveur"),
    ] {
        with_locale(loc, || {
            let mut s = crate::init();
            let mut launcher = Launcher::fixture();
            launcher.address = TextEdit::new("");
            s.screen = crate::Screen::Launcher(Box::new(launcher));
            let mut rt = Runtime::new(s, crate::view, (412.0, 915.0), Env::new(false, 1.0));
            rt.frame(0.0);
            let a11y = rt.a11y_json();
            assert!(
                a11y.contains(expected),
                "locale {loc} missing expected label {expected:?}"
            );
            assert_eq!(t("folderSelection.browseMenu.addField"), expected);
        });
    }
}

#[test]
fn device_approval_action_requires_a_plain_https_server_address() {
    let mut s = crate::init();
    let mut launcher = Launcher::fixture();
    launcher.address = TextEdit::new("http://server.example");
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    let mut rt = Runtime::new(s, crate::view, (412.0, 915.0), Env::new(false, 1.0));
    rt.poll = Some(|s, _, _| super::access_request::poll(s.screen.launcher_mut().unwrap()));
    rt.frame(0.0);
    assert!(rt.find("request-device-access").is_none());
    rt.update(|s, _| {
        s.screen.launcher_mut().unwrap().address = TextEdit::new("https://server.example");
    });
    rt.frame(0.02);
    assert!(rt.find("request-device-access").is_some());
    let mut updates = None;
    rt.update(|s, _| {
        updates = Some(s.screen.launcher_mut().unwrap().access_request.begin());
    });
    rt.frame(0.02);
    assert!(rt.find("cancel-device-access").is_some());
    drop(updates.take());
    rt.frame(0.02);
    assert!(rt.find("cancel-device-access").is_none());
    rt.update(|s, _| {
        let l = s.screen.launcher_mut().unwrap();
        l.access_request = Default::default();
        l.address = TextEdit::new("https://server.example/remote-pair#once");
    });
    rt.frame(0.02);
    assert!(rt.find("request-device-access").is_none());
}

#[test]
fn saved_server_device_approval_cancel_keeps_the_open_project() {
    let address = "https://family.example";
    let backend = Backend::unauthenticated(address).unwrap();
    let mut launcher = Launcher::fixture();
    launcher.saved_server = Some(saved_server::Selection::fixture_connected(
        codenomad_client::settings::servers::RemoteServerProfile {
            id: "srv-family".into(),
            name: "Family".into(),
            base_url: address.into(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        },
        backend.clone(),
        "server-family".into(),
    ));
    launcher.connection = Some(backend);
    launcher.project = Some(Project {
        id: "p-family".into(),
        path: "/projects/family".into(),
        temporary: false,
    });
    launcher.authentication_required = true;
    launcher.saved_server_connecting = true;
    launcher.pending = true;
    let _updates = launcher.access_request.begin();
    let (out, result) = codenomad_client::bounded(1);
    launcher.result = Some(result);

    let mut s = crate::init();
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    let mut rt = Runtime::new(s, crate::view, (412.0, 915.0), Env::new(false, 1.0));
    rt.frame(0.0);
    assert!(rt.a11y_json().contains(t("alertDialog.actions.cancel")));
    click_key(&mut rt, "saved-server-cancel-approval");

    let l = rt.state.screen.launcher().unwrap();
    assert!(out.is_closed(), "Cancel must stop the pending connection");
    assert!(!l.pending && !l.saved_server_connecting);
    assert!(!l.access_request.active());
    assert_eq!(l.project.as_ref().unwrap().id, "p-family");
    assert_eq!(l.saved_server.as_ref().unwrap().profile.id, "srv-family");
    assert!(l.authentication_required);
}

#[test]
fn saved_device_approval_browse_saves_only_the_address_and_connects_with_the_grant() {
    let origin = "https://family.opentunnel.xyz";
    let proof = "x".repeat(32);
    let grant = format!("{origin}/remote-pair#{proof}");
    let approved = Arc::new(AtomicBool::new(false));
    let decision = approved.clone();
    let ticket = proof.clone();
    let requester = MockServer::start(move |request| match request.path.as_str() {
        "/api/remote-control/device-requests" => {
            assert_eq!(request.method, "POST");
            assert_eq!(request.origin.as_deref(), Some(origin));
            (
                "200 OK",
                vec![],
                serde_json::json!({"code":"H6P3WD","proof":ticket,"expiresIn":180}).to_string(),
            )
        }
        "/api/remote-control/device-requests/claim" => {
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&request.body).unwrap()["proof"],
                ticket
            );
            if decision.load(Ordering::Acquire) {
                ("200 OK", vec![], r#"{"state":"approvedForServer"}"#.into())
            } else {
                ("409 Conflict", vec![], r#"{"code":"approval_full"}"#.into())
            }
        }
        "/api/remote-control/device-requests/cancel" => {
            assert_eq!(request.method, "POST");
            assert_eq!(request.origin.as_deref(), Some(origin));
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&request.body).unwrap(),
                serde_json::json!({"proof":ticket})
            );
            ("204 No Content", vec![], String::new())
        }
        _ => ("404 Not Found", vec![], "{}".into()),
    });
    let home =
        MockServer::start(
            move |request| match (request.method.as_str(), request.path.as_str()) {
                ("POST", "/api/remote-servers/probe") => (
                    "200 OK",
                    vec![],
                    serde_json::json!({"ok":true,"normalizedUrl":origin}).to_string(),
                ),
                ("POST", path)
                    if path.starts_with("/api/remote-servers/") && path.ends_with("/connect") =>
                {
                    (
                        "200 OK",
                        vec![("X-CodeNomad-Backend-Authority".into(), "r".repeat(43))],
                        "{}".into(),
                    )
                }
                _ => ("404 Not Found", vec![], "{}".into()),
            },
        );
    let mut s = crate::init();
    let mut launcher = Launcher::fixture();
    launcher.connection = Some(Backend::unauthenticated(&home.base).unwrap());
    launcher.version_meta = Some(VersionMeta {
        servers_usable: Some(true),
        servers_manageable: Some(true),
        secret_entry_allowed: Some(true),
        ..Default::default()
    });
    launcher.pairing_loopback_base = Some(requester.base.clone());
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    let mut rt = Runtime::new(s, crate::view, (412.0, 915.0), Env::new(false, 1.0));
    rt.poll = Some(|s, _, _| server_add::poll(s));
    rt.frame(0.0);
    click_key(&mut rt, server_add::INPUT_KEY);
    rt.paste(origin);
    rt.frame(0.02);
    click_key(&mut rt, "browse-request-device-access");
    pump_until(&mut rt, |s| {
        s.screen
            .launcher()
            .unwrap()
            .server_add
            .shows_device_limit_for_test()
    });
    assert!(
        rt.a11y_json()
            .contains(crate::strings::t("remoteControl.approval.full"))
    );
    assert!(rt.a11y_json().contains("H6P3WD"));
    assert!(!rt.a11y_json().contains(&proof));
    click_key(&mut rt, "browse-cancel-device-access");
    pump_until(&mut rt, |s| {
        !s.screen.launcher().unwrap().server_add.is_busy_for_test()
            && requester
                .requests()
                .iter()
                .any(|r| r.path == "/api/remote-control/device-requests/cancel")
    });
    assert!(!home.requests().iter().any(|r| r.method == "PATCH"));
    click_key(&mut rt, "browse-request-device-access");
    pump_until(&mut rt, |s| {
        s.screen
            .launcher()
            .unwrap()
            .server_add
            .shows_request_code_for_test()
    });
    approved.store(true, Ordering::Release);
    pump_until(&mut rt, |s| {
        !s.screen.launcher().unwrap().server_add.is_busy_for_test()
    });

    let requests = home.requests();
    assert!(!requests.iter().any(|r| r.method == "PATCH"));
    let connect = requests
        .iter()
        .find(|r| r.path.ends_with("/connect"))
        .unwrap();
    let body: serde_json::Value = serde_json::from_str(&connect.body).unwrap();
    assert_eq!(body["pairingLink"], grant);
    assert!(body["expected"].is_null());
    assert_eq!(body["stagedProfile"]["baseUrl"], origin);
    assert!(
        rt.state
            .screen
            .launcher()
            .unwrap()
            .server_add
            .input
            .text
            .is_empty()
    );
}

#[test]
fn pairing_link_connects_without_password_persists_and_reauthenticates() {
    let store = TempStoreDir::new();
    let origin = "https://codenomad-demo.opentunnel.xyz";
    let pair_code = "pairCode_0123456789abcdef_012345";
    let pair_code_2 = "pairCode_SECOND_0123456789abcdef";
    let device_token = "deviceTok_0123456789abcdef_0123456789ABCDEF";
    let device_token_2 = "deviceTok_SECOND_0123456789abcdef_012345678";
    let active_token = Arc::new(Mutex::new(device_token.to_owned()));
    let active_token_srv = active_token.clone();

    let server = MockServer::start(move |req| {
        if req.method == "POST" && req.path == "/api/remote-control/pair" {
            let ok_origin = req.origin.as_deref() == Some(origin);
            if ok_origin && req.body.contains(pair_code) {
                return (
                    "200 OK",
                    vec![
                        (
                            "Set-Cookie".into(),
                            format!(
                                "__Host-codenomad_device={device_token}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=34560000"
                            ),
                        ),
                        ("Cache-Control".into(), "no-store".into()),
                    ],
                    r#"{"device":{"id":"11111111-1111-4111-8111-111111111111","name":"Android · Browser"}}"#.into(),
                );
            }
            if ok_origin && req.body.contains(pair_code_2) {
                *active_token_srv.lock().unwrap() = device_token_2.to_owned();
                return (
                    "200 OK",
                    vec![
                        (
                            "Set-Cookie".into(),
                            format!(
                                "__Host-codenomad_device={device_token_2}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=34560000"
                            ),
                        ),
                        ("Cache-Control".into(), "no-store".into()),
                    ],
                    r#"{"device":{"id":"22222222-2222-4222-8222-222222222222","name":"Android · Browser"}}"#.into(),
                );
            }
            return (
                "401 Unauthorized",
                vec![],
                r#"{"error":"This pairing link is invalid, already used or expired"}"#.into(),
            );
        }
        let current = active_token_srv.lock().unwrap().clone();
        let authed = req.origin.as_deref() == Some(origin)
            && req
                .cookie
                .as_deref()
                .is_some_and(|c| c.contains(&format!("__Host-codenomad_device={current}")));
        if req.method == "GET" && req.path == "/api/auth/status" {
            return if authed {
                ("200 OK", vec![], r#"{"authenticated":true}"#.into())
            } else {
                (
                    "200 OK",
                    vec![],
                    r#"{"authenticated":false,"pairingRequired":true}"#.into(),
                )
            };
        }
        if !authed {
            return (
                "401 Unauthorized",
                vec![],
                r#"{"error":"This device is not paired"}"#.into(),
            );
        }
        if req.method == "GET" && req.path == "/api/meta" {
            return (
                "200 OK",
                vec![],
                r#"{"serverId":"srv-remote-1","apiContract":1,"serverVersion":"1.2.3"}"#.into(),
            );
        }
        if req.method == "GET" && req.path == "/api/workspaces" {
            return (
                "200 OK",
                vec![],
                r#"[{"id":"ws-remote","location":{"directory":"/srv/demo"},"name":"demo"}]"#.into(),
            );
        }
        if req.method == "GET" && req.path == "/api/events" {
            return ("200 OK", vec![], String::new());
        }
        ("404 Not Found", vec![], r#"{"error":"Not found"}"#.into())
    });

    // 1. Paste pairing link into server-address; password field hides immediately.
    let mut s = crate::init();
    let mut launcher = Launcher::fixture();
    launcher.address = TextEdit::new("");
    launcher.password = TextEdit::new("");
    launcher.pairing_loopback_base = Some(server.base.clone());
    launcher.pairing_store_dir = Some(store.0.clone());
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    let mut rt = Runtime::new(s, crate::view, (412.0, 915.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);

    click_key(&mut rt, "server-address");
    rt.paste(&format!("{origin}/remote-pair#{pair_code}"));
    rt.frame(0.02);
    assert!(
        rt.find("server-password").is_none(),
        "password field must hide as soon as a pairing link is pasted"
    );

    // 2. Click Connect without any password.
    click_key(&mut rt, "connect");
    // Pairing code must be cleared from UI state immediately before dispatch settles.
    assert_eq!(
        rt.state.screen.launcher().unwrap().address.text,
        origin,
        "one-use pairing code must be stripped from address field immediately"
    );
    assert!(!rt.a11y_json().contains(pair_code));

    pump_until(&mut rt, |s| {
        s.screen
            .launcher()
            .is_some_and(|l| l.connection.is_some() && !l.pending)
    });

    let l = rt.state.screen.launcher().unwrap();
    assert!(l.is_paired_session());
    assert_eq!(l.server_id.as_deref(), Some("srv-remote-1"));
    assert_eq!(l.projects.len(), 1);
    assert_eq!(l.projects[0].id, "ws-remote");
    assert!(l.error.is_none());

    let reqs = server.requests();
    assert!(
        reqs.iter()
            .any(|r| r.method == "POST" && r.path == "/api/remote-control/pair"),
        "expected /api/remote-control/pair exchange"
    );
    assert!(
        reqs.iter().all(|r| r.path != "/api/auth/login"),
        "pairing must never invoke password login"
    );
    let saved = crate::platform::paired_device::load(Some(&store.0)).expect("persisted device");
    assert_eq!(saved.server_origin, origin);
    assert_eq!(saved.credential(), device_token);

    // 3. Simulate restart: fresh Launcher restores persisted paired device automatically.
    let mut s2 = crate::init();
    let mut launcher2 = Launcher::fixture();
    launcher2.address = TextEdit::new("");
    launcher2.pairing_loopback_base = Some(server.base.clone());
    launcher2.pairing_store_dir = Some(store.0.clone());
    launcher2.restore_saved_pairing_for_test();
    s2.screen = crate::Screen::Launcher(Box::new(launcher2));
    let mut rt2 = Runtime::new(s2, crate::view, (412.0, 915.0), Env::new(false, 1.0));
    rt2.poll = Some(crate::poll);
    pump_until(&mut rt2, |s| {
        s.screen
            .launcher()
            .is_some_and(|l| l.connection.is_some() && !l.pending)
    });
    assert!(rt2.state.screen.launcher().unwrap().is_paired_session());
    assert_eq!(rt2.state.screen.launcher().unwrap().projects.len(), 1);

    // 4. Revoke device -> authentication_required clears persisted token, keeps address editable,
    // hides password, and re-pairing via open_url restores the session cleanly.
    let expired = rt2
        .state
        .screen
        .launcher()
        .unwrap()
        .connection
        .clone()
        .unwrap();
    assert!(crate::settings::authentication_required(
        &mut rt2.state,
        &expired
    ));
    assert!(
        crate::platform::paired_device::load(Some(&store.0)).is_none(),
        "revoked persisted credential must be removed"
    );
    rt2.frame(0.02);
    assert!(rt2.find("server-password").is_none());
    // Clicking and pasting into server-address must work while re-pairing a revoked paired device.
    rt2.state.screen.launcher_mut().unwrap().address = TextEdit::new("");
    rt2.frame(0.02);
    click_key(&mut rt2, "server-address");
    rt2.paste("probe-editable");
    rt2.frame(0.02);
    assert_eq!(
        rt2.state.screen.launcher().unwrap().address.text,
        "probe-editable",
        "server-address must stay editable when re-pairing a revoked paired device"
    );
    click_key(&mut rt2, "connect");
    let l = rt2.state.screen.launcher().unwrap();
    assert_eq!(l.error, Some("remoteBrowse.pairingLinkInvalid"));
    assert!(!l.pending);

    let re_pair_url = format!("{origin}/remote-pair#{pair_code_2}");
    rt2.update(move |s, tx| open_url(s, &re_pair_url, tx));
    pump_until(&mut rt2, |s| {
        s.screen
            .launcher()
            .is_some_and(|l| !l.authentication_required && !l.pending)
    });
    let re_saved = crate::platform::paired_device::load(Some(&store.0)).expect("re-paired saved");
    assert_eq!(re_saved.credential(), device_token_2);
}

#[test]
fn expired_rate_limited_and_cleartext_pairing_links_report_errors_without_leaking_code() {
    let store = TempStoreDir::new();
    let origin = "https://codenomad-err.opentunnel.xyz";
    let server = MockServer::start(move |req| {
        if req.method == "POST" && req.path == "/api/remote-control/pair" {
            if req.body.contains("rate_limited_secret") {
                return (
                    "429 Too Many Requests",
                    vec![],
                    r#"{"error":"Pairing rate limited"}"#.into(),
                );
            }
            return (
                "401 Unauthorized",
                vec![],
                r#"{"error":"This pairing link is invalid, already used or expired"}"#.into(),
            );
        }
        ("404 Not Found", vec![], r#"{"error":"Not found"}"#.into())
    });

    let mut s = crate::init();
    let mut launcher = Launcher::fixture();
    launcher.address = TextEdit::new("");
    launcher.pairing_loopback_base = Some(server.base.clone());
    launcher.pairing_store_dir = Some(store.0.clone());
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    let mut rt = Runtime::new(s, crate::view, (412.0, 915.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);

    // 1. Cleartext HTTP pairing link is rejected locally with zero HTTP requests and secret wiped.
    click_key(&mut rt, "server-address");
    rt.paste("http://192.168.1.20:9898/remote-pair#cleartext_secret_token");
    rt.frame(0.02);
    click_key(&mut rt, "connect");
    let l = rt.state.screen.launcher().unwrap();
    assert_eq!(l.error, Some("remoteBrowse.secretEntryForbidden"));
    assert!(l.address.text.is_empty());
    assert!(!rt.a11y_json().contains("cleartext_secret_token"));
    assert!(server.requests().is_empty());

    // A malformed HTTPS pairing link is rejected before contacting the server.
    rt.state.screen.launcher_mut().unwrap().address =
        TextEdit::new(format!("{origin}/remote-pair#"));
    rt.frame(0.02);
    click_key(&mut rt, "connect");
    let l = rt.state.screen.launcher().unwrap();
    assert_eq!(l.error, Some("remoteBrowse.pairingLinkInvalid"));
    assert!(server.requests().is_empty());

    // Expired HTTPS pairing link shows pairingExpired and never leaks the code.
    click_key(&mut rt, "server-address");
    rt.paste(&format!("{origin}/remote-pair#expired_secret_token_999"));
    rt.frame(0.02);
    click_key(&mut rt, "connect");
    pump_until(&mut rt, |s| s.screen.launcher().is_some_and(|l| !l.pending));
    let l = rt.state.screen.launcher().unwrap();
    assert!(l.connection.is_none());
    assert_eq!(l.error, Some("remoteBrowse.pairingExpired"));
    assert!(!l.address.text.contains("expired_secret_token_999"));
    assert!(!rt.a11y_json().contains("expired_secret_token_999"));
    assert!(rt.a11y_json().contains(t("remoteBrowse.pairingExpired")));

    // Rate-limited response shows pairingRateLimited.
    rt.state.screen.launcher_mut().unwrap().address =
        TextEdit::new(format!("{origin}/remote-pair#rate_limited_secret"));
    rt.frame(0.02);
    click_key(&mut rt, "connect");
    pump_until(&mut rt, |s| s.screen.launcher().is_some_and(|l| !l.pending));
    let l = rt.state.screen.launcher().unwrap();
    assert_eq!(l.error, Some("remoteBrowse.pairingRateLimited"));
    assert!(!rt.a11y_json().contains("rate_limited_secret"));
}

#[test]
fn password_protected_direct_server_requests_password_and_connects() {
    let expected_pw = "direct-secret-42";
    let session_cookie = "cn_sess_direct_12345";
    let server = MockServer::start(move |req| {
        if req.method == "POST" && req.path == "/api/auth/login" {
            if req.body.contains(expected_pw) {
                return (
                    "200 OK",
                    vec![(
                        "Set-Cookie".into(),
                        format!("codenomad_session={session_cookie}; Path=/; HttpOnly"),
                    )],
                    r#"{"authenticated":true}"#.into(),
                );
            }
            return (
                "401 Unauthorized",
                vec![],
                r#"{"error":"Invalid credentials"}"#.into(),
            );
        }
        let authed = req
            .cookie
            .as_deref()
            .is_some_and(|c| c.contains(&format!("codenomad_session={session_cookie}")));
        if req.method == "GET" && req.path == "/api/auth/status" {
            return if authed {
                ("200 OK", vec![], r#"{"authenticated":true}"#.into())
            } else {
                ("200 OK", vec![], r#"{"authenticated":false}"#.into())
            };
        }
        if !authed {
            return (
                "401 Unauthorized",
                vec![],
                r#"{"error":"Authentication required"}"#.into(),
            );
        }
        if req.method == "GET" && req.path == "/api/meta" {
            return (
                "200 OK",
                vec![],
                r#"{"serverId":"srv-local-pw","apiContract":1,"serverVersion":"1.2.3"}"#.into(),
            );
        }
        if req.method == "GET" && req.path == "/api/workspaces" {
            return (
                "200 OK",
                vec![],
                r#"[{"id":"ws-local","location":{"directory":"/local/repo"},"name":"repo"}]"#
                    .into(),
            );
        }
        if req.method == "GET" && req.path == "/api/events" {
            return ("200 OK", vec![], String::new());
        }
        ("404 Not Found", vec![], r#"{"error":"Not found"}"#.into())
    });

    let mut s = crate::init();
    let mut launcher = Launcher::fixture();
    launcher.address = TextEdit::new(&server.base);
    launcher.password = TextEdit::new("");
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    let mut rt = Runtime::new(s, crate::view, (412.0, 915.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);

    // 1. Connecting without a password to a password-protected server flags password_required.
    click_key(&mut rt, "connect");
    pump_until(&mut rt, |s| s.screen.launcher().is_some_and(|l| !l.pending));
    let l = rt.state.screen.launcher().unwrap();
    assert!(l.connection.is_none());
    assert!(l.password_required);
    assert_eq!(l.error, Some("remoteBrowse.connectionRequired"));
    assert!(show_password_field(
        &l.address.text,
        &l.password.text,
        l.authentication_required,
        l.password_required,
        l.is_paired_session(),
        true
    ));

    // 2. Supplying the password signs in cleanly and clears password_required.
    rt.state.screen.launcher_mut().unwrap().password = TextEdit::new(expected_pw);
    rt.frame(0.02);
    click_key(&mut rt, "connect");
    pump_until(&mut rt, |s| {
        s.screen
            .launcher()
            .is_some_and(|l| l.connection.is_some() && !l.pending)
    });
    let l = rt.state.screen.launcher().unwrap();
    assert!(!l.is_paired_session());
    assert!(!l.password_required);
    assert_eq!(l.server_id.as_deref(), Some("srv-local-pw"));
    assert_eq!(l.projects.len(), 1);
    assert!(l.password.text.is_empty());
}

#[test]
fn qr_scan_button_is_android_only_and_hidden_for_password_reauth() {
    assert!(!qr_scan_available(false, false));
    assert!(!qr_scan_available(true, false));
    assert!(qr_scan_available(false, true));
    assert!(!qr_scan_available(true, true));

    // Desktop default renders no QR scan button.
    let mut desktop = crate::init();
    let mut launcher = Launcher::fixture();
    launcher.address = TextEdit::new("");
    desktop.screen = crate::Screen::Launcher(Box::new(launcher));
    let mut rt_desktop = Runtime::new(desktop, crate::view, (412.0, 915.0), Env::new(false, 1.0));
    rt_desktop.frame(0.0);
    assert!(rt_desktop.find("scan-qr-code").is_none());

    // Android disconnected connect screen renders compact QR button beside server-address.
    with_locale("fr", || {
        let mut s = crate::init();
        let mut launcher = Launcher::fixture();
        launcher.address = TextEdit::new("");
        launcher.qr_scan_enabled_for_test = true;
        s.screen = crate::Screen::Launcher(Box::new(launcher));
        let mut rt = Runtime::new(s, crate::view, (412.0, 915.0), Env::new(false, 1.0));
        rt.frame(0.0);
        assert!(rt.find("scan-qr-code").is_some());
        assert!(rt.a11y_json().contains(t("remoteControl.pairing.qrAlt")));

        // Paired re-authentication keeps QR scan available.
        rt.update(|s, _| {
            let paired_backend = Backend::connect_with_device_cookie(
                "https://paired.example",
                "cn_dev_test_token_12345",
            )
            .expect("paired backend");
            let l = s.screen.launcher_mut().unwrap();
            l.connection = Some(paired_backend);
            l.authentication_required = true;
        });
        rt.frame(0.02);
        assert!(rt.find("scan-qr-code").is_some());

        // Password-only re-authentication locks address and hides QR scan.
        rt.update(|s, _| {
            let direct_backend =
                Backend::unauthenticated("http://127.0.0.1:9898/").expect("direct backend");
            let l = s.screen.launcher_mut().unwrap();
            l.connection = Some(direct_backend);
            l.authentication_required = true;
        });
        rt.frame(0.02);
        assert!(rt.find("scan-qr-code").is_none());
    });
}

#[test]
fn qr_scan_pairs_repairs_and_handles_cancel_without_leaking_secret() {
    let store = TempStoreDir::new();
    let origin = "https://codenomad-qr.opentunnel.xyz";
    let pair_code_1 = "qrSecretOne_0123456789abcdef";
    let pair_code_2 = "qrSecretTwo_fedcba9876543210";
    let device_token_1 = "cn_dev_qr_token_111111111111";
    let device_token_2 = "cn_dev_qr_token_222222222222";
    let active_token = Arc::new(Mutex::new(device_token_1.to_owned()));
    let active_for_server = active_token.clone();

    let server = MockServer::start(move |req| {
        if req.method == "POST" && req.path == "/api/remote-control/pair" {
            if req.body.contains(pair_code_1) {
                return (
                    "200 OK",
                    vec![(
                        "Set-Cookie".into(),
                        format!(
                            "__Host-codenomad_device={device_token_1}; Path=/; Secure; HttpOnly; SameSite=Lax"
                        ),
                    )],
                    r#"{"device":{"id":"qr-dev-1","name":"CodeNomad (Android)"}}"#.into(),
                );
            }
            if req.body.contains(pair_code_2) {
                *active_for_server.lock().unwrap() = device_token_2.to_owned();
                return (
                    "200 OK",
                    vec![(
                        "Set-Cookie".into(),
                        format!(
                            "__Host-codenomad_device={device_token_2}; Path=/; Secure; HttpOnly; SameSite=Lax"
                        ),
                    )],
                    r#"{"device":{"id":"qr-dev-2","name":"CodeNomad (Android)"}}"#.into(),
                );
            }
            return (
                "401 Unauthorized",
                vec![],
                r#"{"error":"Invalid or expired pairing code"}"#.into(),
            );
        }
        let expected_cookie = format!(
            "__Host-codenomad_device={}",
            active_for_server.lock().unwrap()
        );
        let authed = req
            .cookie
            .as_deref()
            .is_some_and(|c| c.contains(&expected_cookie));
        if req.method == "GET" && req.path == "/api/auth/status" {
            return if authed {
                ("200 OK", vec![], r#"{"authenticated":true}"#.into())
            } else {
                (
                    "200 OK",
                    vec![],
                    r#"{"authenticated":false,"pairingRequired":true}"#.into(),
                )
            };
        }
        if !authed {
            return (
                "401 Unauthorized",
                vec![],
                r#"{"error":"Unauthorized"}"#.into(),
            );
        }
        if req.method == "GET" && req.path == "/api/meta" {
            return (
                "200 OK",
                vec![],
                r#"{"serverId":"srv-qr-1","apiContract":1,"serverVersion":"1.2.3"}"#.into(),
            );
        }
        if req.method == "GET" && req.path == "/api/workspaces" {
            return (
                "200 OK",
                vec![],
                r#"[{"id":"ws-qr","location":{"directory":"/home/user/qr-repo"},"name":"qr-repo"}]"#
                    .into(),
            );
        }
        if req.method == "GET" && req.path == "/api/events" {
            return ("200 OK", vec![], String::new());
        }
        ("404 Not Found", vec![], r#"{"error":"Not found"}"#.into())
    });

    let mut s = crate::init();
    let mut launcher = Launcher::fixture();
    launcher.address = TextEdit::new("");
    launcher.pairing_loopback_base = Some(server.base.clone());
    launcher.pairing_store_dir = Some(store.0.clone());
    launcher.qr_scan_enabled_for_test = true;
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    let mut rt = Runtime::new(s, crate::view, (412.0, 915.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);

    // 1. Tapping QR button starts a handle-based pick with the internal QR MIME type.
    click_key(&mut rt, "scan-qr-code");
    let (kind, opts) = rt.file_dialog().expect("QR pick dialog requested");
    assert_eq!(kind, rune::file_dialog::FileDialogKind::Open);
    assert!(rt.file_dialog_handles());
    assert!(
        opts.filters
            .iter()
            .flat_map(|(_, exts)| exts.iter())
            .any(|mime| mime == ANDROID_QR_SCAN_MIME),
        "expected internal QR MIME type in filters: {:?}",
        opts.filters
    );
    assert!(rt.state.screen.launcher().unwrap().qr_scan_pending);

    // 2. Cancelling (Back / Close) resets pending state quietly with zero error or network calls.
    rt.resolve_file_dialog_handle(None).unwrap();
    rt.frame(0.02);
    let l = rt.state.screen.launcher().unwrap();
    assert!(!l.qr_scan_pending);
    assert!(l.error.is_none());
    assert!(server.requests().is_empty());

    // 3. Scanning a valid HTTPS pairing QR connects, saves credential, and never exposes code.
    click_key(&mut rt, "scan-qr-code");
    let qr_url_1 = format!("{origin}/remote-pair#{pair_code_1}");
    rt.resolve_file_dialog_handle(Some(rune::file_dialog::FileHandle::from_bytes(
        "qr",
        qr_url_1.into_bytes(),
    )))
    .unwrap();
    pump_until(&mut rt, |s| {
        s.screen
            .launcher()
            .is_some_and(|l| l.connection.is_some() && !l.pending && !l.qr_scan_pending)
    });
    let l = rt.state.screen.launcher().unwrap();
    assert!(l.is_paired_session());
    assert_eq!(l.server_id.as_deref(), Some("srv-qr-1"));
    assert_eq!(l.projects.len(), 1);
    assert!(!l.address.text.contains(pair_code_1));
    assert!(!rt.a11y_json().contains(pair_code_1));
    let saved = crate::platform::paired_device::load(Some(&store.0)).expect("saved credential");
    assert_eq!(saved.credential(), device_token_1);

    // 4. Revoked paired device can re-pair by tapping QR scan again, even if scope renews mid-scan.
    let expired = l.connection.clone().unwrap();
    assert!(crate::settings::authentication_required(
        &mut rt.state,
        &expired
    ));
    rt.frame(0.02);
    assert!(rt.find("scan-qr-code").is_some());
    click_key(&mut rt, "scan-qr-code");
    assert!(rt.state.screen.launcher().unwrap().qr_scan_pending);
    // Connect button stays disabled and ignored while a QR scan is pending.
    rt.frame(0.02);
    let reqs_before_connect = server.requests().len();
    click_key(&mut rt, "connect");
    rt.frame(0.02);
    assert_eq!(server.requests().len(), reqs_before_connect);
    // Renewing scope while the camera activity is open must not strand qr_scan_pending.
    rt.update(|s, _| s.show_launcher());
    let qr_url_2 = format!("{origin}/remote-pair#{pair_code_2}");
    rt.resolve_file_dialog_handle(Some(rune::file_dialog::FileHandle::from_bytes(
        "qr",
        qr_url_2.into_bytes(),
    )))
    .unwrap();
    pump_until(&mut rt, |s| {
        s.screen
            .launcher()
            .is_some_and(|l| !l.authentication_required && !l.pending && !l.qr_scan_pending)
    });
    let l = rt.state.screen.launcher().unwrap();
    assert!(!l.address.text.contains(pair_code_2));
    assert!(!rt.a11y_json().contains(pair_code_2));
    let re_saved = crate::platform::paired_device::load(Some(&store.0)).expect("re-paired saved");
    assert_eq!(re_saved.credential(), device_token_2);
}

#[test]
fn qr_scan_repair_rejects_mismatched_server_and_deep_link_fences_stale_scan() {
    let store = TempStoreDir::new();
    let origin = "https://codenomad-qr-mismatch.opentunnel.xyz";
    let pair_code_initial = "qrInit_0123456789abcdef";
    let pair_code_wrong = "qrWrongSrv_0123456789ab";
    let pair_code_deeplink = "qrDeepLink_0123456789ab";
    let device_token = "cn_dev_qr_mismatch_token";
    let current_server_id = Arc::new(Mutex::new("srv-qr-original".to_owned()));
    let server_id_for_mock = current_server_id.clone();

    let server = MockServer::start(move |req| {
        if req.method == "POST" && req.path == "/api/remote-control/pair" {
            return (
                "200 OK",
                vec![(
                    "Set-Cookie".into(),
                    format!(
                        "__Host-codenomad_device={device_token}; Path=/; Secure; HttpOnly; SameSite=Lax"
                    ),
                )],
                r#"{"device":{"id":"qr-dev-m","name":"CodeNomad (Android)"}}"#.into(),
            );
        }
        if req.method == "GET" && req.path == "/api/meta" {
            let sid = server_id_for_mock.lock().unwrap().clone();
            return (
                "200 OK",
                vec![],
                format!(r#"{{"serverId":"{sid}","apiContract":1,"serverVersion":"1.2.3"}}"#),
            );
        }
        if req.method == "GET" && req.path == "/api/workspaces" {
            return ("200 OK", vec![], r#"[]"#.into());
        }
        if req.method == "GET" && req.path == "/api/events" {
            return ("200 OK", vec![], String::new());
        }
        ("404 Not Found", vec![], r#"{"error":"Not found"}"#.into())
    });

    let mut s = crate::init();
    let mut launcher = Launcher::fixture();
    launcher.address = TextEdit::new("");
    launcher.pairing_loopback_base = Some(server.base.clone());
    launcher.pairing_store_dir = Some(store.0.clone());
    launcher.qr_scan_enabled_for_test = true;
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    let mut rt = Runtime::new(s, crate::view, (412.0, 915.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);

    // 1. Pair initially against srv-qr-original.
    let initial_url = format!("{origin}/remote-pair#{pair_code_initial}");
    rt.update(move |s, _| apply_qr_scan_payload(s, &initial_url));
    pump_until(&mut rt, |s| {
        s.screen
            .launcher()
            .is_some_and(|l| l.connection.is_some() && !l.pending)
    });
    assert_eq!(
        rt.state.screen.launcher().unwrap().server_id.as_deref(),
        Some("srv-qr-original")
    );

    // 2. Require re-pairing and switch mock server identity -> QR re-pair must fail with incompatible.
    let expired = rt
        .state
        .screen
        .launcher()
        .unwrap()
        .connection
        .clone()
        .unwrap();
    assert!(crate::settings::authentication_required(
        &mut rt.state,
        &expired
    ));
    *current_server_id.lock().unwrap() = "srv-qr-impostor".to_owned();
    let wrong_url = format!("{origin}/remote-pair#{pair_code_wrong}");
    rt.update(move |s, _| apply_qr_scan_payload(s, &wrong_url));
    pump_until(&mut rt, |s| s.screen.launcher().is_some_and(|l| !l.pending));
    let l = rt.state.screen.launcher().unwrap();
    assert!(l.authentication_required);
    assert_eq!(l.error, Some("remoteBrowse.incompatible"));

    // 3. Start a QR scan, then receive an OS deep link before the QR returns -> stale QR is fenced.
    *current_server_id.lock().unwrap() = "srv-qr-original".to_owned();
    rt.frame(0.02);
    click_key(&mut rt, "scan-qr-code");
    assert!(rt.state.screen.launcher().unwrap().qr_scan_pending);
    let deep_url = format!("{origin}/remote-pair#{pair_code_deeplink}");
    rt.update(move |s, tx| open_url(s, &deep_url, tx));
    // Resolve the now-stale QR dialog with an error: generation fence must ignore it cleanly.
    rt.resolve_file_dialog_handle(Some(rune::file_dialog::FileHandle::from_bytes(
        "qr",
        b"not-a-pairing-link".to_vec(),
    )))
    .unwrap();
    pump_until(&mut rt, |s| {
        s.screen
            .launcher()
            .is_some_and(|l| !l.authentication_required && !l.pending && !l.qr_scan_pending)
    });
    assert!(rt.state.screen.launcher().unwrap().error.is_none());
}

#[test]
fn qr_scan_rejects_invalid_insecure_non_pairing_and_camera_errors() {
    assert_eq!(
        qr_scan_error_key("camera_permission_denied"),
        "interruption.permission"
    );
    assert_eq!(
        qr_scan_error_key("camera_unavailable"),
        "settings.info.actions.failed"
    );
    assert_eq!(qr_scan_error_key("other"), "settings.info.actions.failed");

    let mut s = crate::init();
    let mut launcher = Launcher::fixture();
    launcher.address = TextEdit::new("");
    launcher.qr_scan_enabled_for_test = true;
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    let mut rt = Runtime::new(s, crate::view, (412.0, 915.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);

    // Camera permission denied via real pick completion clears qr_scan_pending and surfaces error.
    for (msg, expected_key) in [
        ("camera_permission_denied", "interruption.permission"),
        ("camera_unavailable", "settings.info.actions.failed"),
    ] {
        click_key(&mut rt, "scan-qr-code");
        let generation = rt.state.screen.launcher().unwrap().qr_scan_generation;
        assert!(rt.state.screen.launcher().unwrap().qr_scan_pending);
        rt.resolve_file_dialog_handle(None).unwrap();
        rt.update(move |s, _| {
            let l = s.screen.launcher_mut().unwrap();
            l.qr_scan_generation = generation;
            l.qr_scan_pending = true;
            finish_qr_scan_pick(
                s,
                generation,
                Err(rune::file_dialog::FileDialogError(msg.into())),
            );
        });
        rt.frame(0.02);
        let l = rt.state.screen.launcher().unwrap();
        assert!(!l.qr_scan_pending);
        assert_eq!(l.error, Some(expected_key));
    }

    // Cleartext HTTP pairing QR is rejected and secret never touches address or a11y tree.
    rt.update(|s, _| {
        apply_qr_scan_payload(
            s,
            "http://192.168.1.20:9898/remote-pair#cleartext_qr_secret",
        );
    });
    rt.frame(0.02);
    let l = rt.state.screen.launcher().unwrap();
    assert_eq!(l.error, Some("remoteBrowse.secretEntryForbidden"));
    assert!(l.address.text.is_empty());
    assert!(!rt.a11y_json().contains("cleartext_qr_secret"));

    // Embedded credentials are rejected cleanly.
    rt.update(|s, _| {
        apply_qr_scan_payload(s, "https://user:pass@host.example/remote-pair#cred_secret");
    });
    rt.frame(0.02);
    assert_eq!(
        rt.state.screen.launcher().unwrap().error,
        Some("folderSelection.browseMenu.errorCredentials")
    );
    assert!(!rt.a11y_json().contains("cred_secret"));

    // Malformed pairing URL (empty fragment) maps to pairingExpired.
    rt.update(|s, _| apply_qr_scan_payload(s, "https://host.example/remote-pair#"));
    rt.frame(0.02);
    assert_eq!(
        rt.state.screen.launcher().unwrap().error,
        Some("remoteBrowse.pairingExpired")
    );

    // Arbitrary non-pairing QR payloads never connect and report remoteBrowse.pairingExpired.
    for payload in [
        "",
        "WIFI:S:Office;T:WPA;P:secret;;",
        "https://evil.example/not-pairing",
        "javascript:alert(1)",
    ] {
        rt.update(move |s, _| apply_qr_scan_payload(s, payload));
        rt.frame(0.02);
        let l = rt.state.screen.launcher().unwrap();
        assert_eq!(
            l.error,
            Some("remoteBrowse.pairingExpired"),
            "payload={payload:?}"
        );
        assert!(!l.pending);
        assert!(l.address.text.is_empty());
    }

    // Oversized payload and invalid UTF-8 delivered through FileHandle fail cleanly.
    for bad_bytes in [vec![b'a'; 5000], vec![0xff, 0xfe, 0xfd]] {
        click_key(&mut rt, "scan-qr-code");
        rt.resolve_file_dialog_handle(Some(rune::file_dialog::FileHandle::from_bytes(
            "qr", bad_bytes,
        )))
        .unwrap();
        pump_until(&mut rt, |s| {
            s.screen.launcher().is_some_and(|l| !l.qr_scan_pending)
        });
        assert_eq!(
            rt.state.screen.launcher().unwrap().error,
            Some("remoteBrowse.pairingExpired")
        );
    }
}
