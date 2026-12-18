use super::super::*;
use super::{MockServer, click_key, pump_until};
use crate::strings::t;
use rune::{Env, Runtime};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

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
    rt.poll = Some(|s, _, tx| super::super::poll(s, tx));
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
fn device_approval_action_requires_a_plain_https_server_address() {
    let mut s = crate::init();
    let mut launcher = Launcher::fixture();
    launcher.address = TextEdit::new("http://server.example");
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    let mut rt = Runtime::new(s, crate::view, (412.0, 915.0), Env::new(false, 1.0));
    rt.poll = Some(|s, _, _| super::super::access_request::poll(s.screen.launcher_mut().unwrap()));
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
