use super::super::*;
use super::{MockServer, TempStoreDir, click_key, pump_until};
use crate::strings::{t, with_locale};
use rune::{Env, Runtime};
use std::sync::{Arc, Mutex};

#[test]
fn qr_scan_button_is_android_only_and_hidden_for_password_reauth() {
    assert!(!qr_scan_available(false, false));
    assert!(!qr_scan_available(true, false));
    assert!(qr_scan_available(false, true));
    assert!(!qr_scan_available(true, true));

    // Desktop default renders no QR scan button; mobile (Android/iOS) enables it.
    let mut desktop = crate::init();
    let mut launcher = Launcher::fixture();
    launcher.address = TextEdit::new("");
    desktop.screen = crate::Screen::Launcher(Box::new(launcher));
    let mut rt_desktop = Runtime::new(desktop, crate::view, (412.0, 915.0), Env::new(false, 1.0));
    rt_desktop.frame(0.0);
    assert_eq!(rt_desktop.find("scan-qr-code").is_some(), cfg!(mobile));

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

#[test]
fn qr_scan_poll_handles_channel_cancel_and_error() {
    let mut s = crate::init();
    let mut launcher = Launcher::fixture();
    launcher.address = TextEdit::new("");
    launcher.qr_scan_enabled_for_test = true;
    launcher.qr_scan_generation = 7;
    launcher.qr_scan_pending = true;
    let (tx, rx) = codenomad_client::bounded(1);
    launcher.qr_scan_read = Some((7, rx));
    s.screen = crate::Screen::Launcher(Box::new(launcher));

    // Quiet cancel (Ok(None)) clears qr_scan_pending without setting an error.
    tx.try_send(Ok(None)).unwrap();
    assert!(super::super::connection::poll_qr_scan(&mut s));
    let l = s.screen.launcher().unwrap();
    assert!(!l.qr_scan_pending);
    assert!(l.error.is_none());

    // Permission error surfaces interruption.permission.
    let (tx_err, rx_err) = codenomad_client::bounded(1);
    let l = s.screen.launcher_mut().unwrap();
    l.qr_scan_generation = 8;
    l.qr_scan_pending = true;
    l.qr_scan_read = Some((8, rx_err));
    tx_err.try_send(Err("interruption.permission")).unwrap();
    assert!(super::super::connection::poll_qr_scan(&mut s));
    let l = s.screen.launcher().unwrap();
    assert!(!l.qr_scan_pending);
    assert_eq!(l.error, Some("interruption.permission"));
}
