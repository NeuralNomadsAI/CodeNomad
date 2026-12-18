use super::super::*;
use super::{MockServer, TempStoreDir, click_key, pump_until};
use crate::strings::{t, with_locale};
use rune::{Env, Runtime};
use std::sync::{Arc, Mutex};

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
