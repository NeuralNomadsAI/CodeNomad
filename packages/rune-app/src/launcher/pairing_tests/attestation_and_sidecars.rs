use super::super::*;
use super::{
    DROP_BEFORE_HEADERS, DROP_DURING_BODY, MockServer, TempStoreDir, click_key, pump_until,
};
use rune::{Env, Runtime};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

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
    let row_id = super::super::device_tabs::key("", "srv-direct", "docs", true);
    let row_key = format!("device-recent-{row_id}");
    let open_key = format!("device-open-{row_id}");
    crate::settings::fixture_state(
        &mut s,
        serde_json::json!({"deviceTabs":{"mobile":{
            "os":"web","deviceName":"Firefox","rows":{(row_id.clone()):{
                "key":row_id,"profile":"","server":"srv-direct","path":"docs",
                "sidecar":true,"name":"Docs","time":4001
            }}
        }}}),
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
    // Recent tabs starts with this browser's own list; the computer's stays one click away.
    assert!(rt.find(&row_key).is_some());
    click_key(&mut rt, "browse");
    assert!(rt.find(&row_key).is_none());
    click_key(&mut rt, "launcher-device-mobile");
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
    fn disabled(node: &rune::rune_json::Value, key: &str) -> bool {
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
