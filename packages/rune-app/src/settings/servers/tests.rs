use super::storage::epoch_ms_to_iso8601;

#[cfg(not(target_arch = "wasm32"))]
use super::super::preferences::Preferences;
#[cfg(not(target_arch = "wasm32"))]
use super::{FlightResult, Servers};
#[cfg(not(target_arch = "wasm32"))]
use crate::files::test_http::{Http, Request, wait};
#[cfg(not(target_arch = "wasm32"))]
use crate::platform;
#[cfg(not(target_arch = "wasm32"))]
use codenomad_client::settings::servers::{self, RemoteServerProfile, ServerError, SshConfig};
#[cfg(not(target_arch = "wasm32"))]
use rune::{TextEdit, col};
#[cfg(not(target_arch = "wasm32"))]
use rune_theme_codenomad::layout::{self, Layout};
#[cfg(not(target_arch = "wasm32"))]
use serde_json::json;
#[cfg(not(target_arch = "wasm32"))]
use std::rc::Rc;

#[test]
fn formats_iso8601_utc_timestamps() {
    assert_eq!(epoch_ms_to_iso8601(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(
        epoch_ms_to_iso8601(1_795_917_600_123),
        "2026-11-29T02:00:00.123Z"
    );
}

#[cfg(not(target_arch = "wasm32"))]
async fn saved_server_fixture() -> (Http, Preferences, RemoteServerProfile) {
    let http = Http::new().await;
    let profile = RemoteServerProfile {
        id: "srv-docs".into(),
        name: "Docs".into(),
        base_url: "http://127.0.0.1:8000".into(),
        skip_tls_verify: false,
        tls_pin: None,
        ssh: Some(SshConfig {
            host: "docs".into(),
        }),
        extra: Default::default(),
    };
    let mut prefs = Preferences::default();
    prefs.fixture();
    prefs.backend = Some(http.backend.clone());
    prefs.apply_remote_servers_snapshot(json!({"remoteServers": [profile]}));
    (http, prefs, profile)
}

#[cfg(not(target_arch = "wasm32"))]
async fn receive_profile_patch(http: &Http, profiles: &[RemoteServerProfile]) -> Request {
    let read = http.accept().await;
    assert!(
        read.header
            .starts_with("GET /api/storage/state/ui?authoritative=1")
    );
    let revision = "ab".repeat(32);
    let body = json!({"remoteServers": profiles}).to_string();
    let headers = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-CodeNomad-Server-Profiles-Revision: {revision}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    read.send(&headers, body.as_bytes()).await;
    let patch = http.accept().await;
    assert!(patch.header.starts_with("PATCH /api/storage/state/ui "));
    let expected = format!("x-codenomad-server-profiles-revision: {revision}");
    assert!(
        patch
            .header
            .lines()
            .any(|line| line.eq_ignore_ascii_case(&expected))
    );
    patch
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn editing_with_another_origins_pairing_link_stages_the_change() {
    platform::block_on(async {
        let (http, mut prefs, mut profile) = saved_server_fixture().await;
        profile.base_url = "https://old.example".into();
        profile.tls_pin = Some("ab".repeat(32).try_into().unwrap());
        profile.ssh = None;
        prefs.apply_remote_servers_snapshot(json!({"remoteServers": [profile]}));
        let mut servers = Servers::default();
        servers.open_editor(Some(&profile), &Preferences::default());
        let link = format!(
            "https://new.example/remote-pair#{}&tlsPin={}",
            "x".repeat(32),
            "cd".repeat(32)
        );
        servers.editor.base_url = TextEdit::new(&link);
        servers.submit_editor(&prefs, true, None);
        assert!(servers.editor.confirm_change);
        servers.submit_editor(&prefs, true, None);
        let request = http.accept().await;
        assert!(
            request
                .header
                .starts_with("POST /api/remote-servers/srv-docs/connect ")
        );
        assert_eq!(request.body["expected"]["baseUrl"], profile.base_url);
        assert_eq!(request.body["expected"]["tlsPin"], "ab".repeat(32));
        assert_eq!(
            request.body["stagedProfile"]["baseUrl"],
            "https://new.example"
        );
        assert_eq!(request.body["pairingLink"], link);
        request.reply(409, json!({"error":"pairing_expired"})).await;
        assert!(matches!(
            wait(servers.flight.take().unwrap().recv()).await.unwrap(),
            FlightResult::EditorFailed {
                error: ServerError::PairingExpired,
                snapshot: None,
                ..
            }
        ));
        http.quiet().await;
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn editing_ssh_keeps_the_pin_for_the_same_origin() {
    platform::block_on(async {
        let (http, mut prefs, mut profile) = saved_server_fixture().await;
        profile.base_url = "https://docs.example:8000".into();
        profile.tls_pin = Some("ab".repeat(32).try_into().unwrap());
        for old_host in [
            None,
            Some(SshConfig {
                host: "old-forward".into(),
            }),
        ] {
            profile.ssh = old_host;
            prefs.apply_remote_servers_snapshot(json!({"remoteServers": [profile]}));
            let mut servers = Servers::default();
            servers.open_editor(Some(&profile), &Preferences::default());
            servers.editor.ssh_host = TextEdit::new("new-forward");
            servers.submit_editor(&prefs, false, None);
            assert!(servers.editor.confirm_change);
            servers.submit_editor(&prefs, false, None);
            let patch = receive_profile_patch(&http, std::slice::from_ref(&profile)).await;
            let saved = servers::parse_profiles(&patch.body).remove(0);
            assert_eq!(saved.ssh.unwrap().host, "new-forward");
            assert_eq!(saved.tls_pin, profile.tls_pin);
            let snapshot = patch.body.clone();
            patch.reply(200, snapshot).await;
            assert!(matches!(
                wait(servers.flight.take().unwrap().recv()).await.unwrap(),
                FlightResult::Saved { .. }
            ));
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn inline_add_distinguishes_invalid_pairing_links_from_invalid_addresses() {
    let prefs = Preferences::default();
    let mut servers = Servers::default();
    for (input, message) in [
        (
            "https://server.example.test/remote-pair#",
            ServerError::PairingLinkInvalid,
        ),
        ("not an address", ServerError::Invalid),
    ] {
        servers.add_input = TextEdit::new(input);
        servers.submit_inline(&prefs, true, None);
        assert_eq!(servers.add_error, Some(message.error_key()));
        assert!(servers.flight.is_none());
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn inline_add_uses_a_fresh_id_even_if_the_cached_profile_changed_or_was_removed() {
    platform::block_on(async {
        let (http, mut prefs, mut cached) = saved_server_fixture().await;
        cached.ssh = None;
        prefs.apply_remote_servers_snapshot(json!({"remoteServers": [cached]}));
        let mut retargeted = cached.clone();
        retargeted.base_url = "http://127.0.0.1:8001".into();
        retargeted.ssh = Some(SshConfig {
            host: "new-docs".into(),
        });
        for live in [vec![retargeted], vec![]] {
            let mut servers = Servers::default();
            servers.add_input = TextEdit::new(&cached.base_url);
            servers.submit_inline(&prefs, false, None);
            let probe = http.accept().await;
            assert!(probe.header.starts_with("POST /api/remote-servers/probe "));
            probe
                .reply(200, json!({"ok": true, "normalizedUrl": cached.base_url}))
                .await;
            let patch = receive_profile_patch(&http, &live).await;
            let saved = servers::parse_profiles(&patch.body);
            assert_eq!(saved.len(), live.len() + 1);
            assert_eq!(&saved[..live.len()], live.as_slice());
            let added = &saved[live.len()];
            assert_ne!(added.id, cached.id);
            assert_eq!(added.base_url, cached.base_url);
            assert!(added.ssh.is_none());
            let snapshot = patch.body.clone();
            patch.reply(200, snapshot).await;
            assert!(matches!(
                wait(servers.flight.take().unwrap().recv()).await.unwrap(),
                FlightResult::Saved { .. }
            ));
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn add_ssh_appends_without_reusing_a_cached_profile_id() {
    platform::block_on(async {
        let (http, prefs, cached) = saved_server_fixture().await;
        let mut retargeted = cached.clone();
        retargeted.base_url = "http://127.0.0.1:8001".into();
        retargeted.ssh = Some(SshConfig {
            host: "new-docs".into(),
        });
        for live in [vec![retargeted], vec![]] {
            let mut servers = Servers::default();
            servers.open_editor(None, &Preferences::default());
            servers.editor.base_url = TextEdit::new(&cached.base_url);
            servers.editor.ssh_host = TextEdit::new("docs");
            servers.submit_editor(&prefs, false, None);
            let patch = receive_profile_patch(&http, &live).await;
            let saved = servers::parse_profiles(&patch.body);
            assert_eq!(saved.len(), live.len() + 1);
            assert_eq!(&saved[..live.len()], live.as_slice());
            let added = &saved[live.len()];
            assert_ne!(added.id, cached.id);
            assert_eq!(added.base_url, cached.base_url);
            assert_eq!(added.ssh, cached.ssh);
            let snapshot = patch.body.clone();
            patch.reply(200, snapshot).await;
            assert!(matches!(
                wait(servers.flight.take().unwrap().recv()).await.unwrap(),
                FlightResult::Saved { .. }
            ));
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn audit_prefs_rename_preserves_an_unrelated_unnamed_server() {
    platform::block_on(async {
        let (http, prefs, original) = saved_server_fixture().await;
        let mut servers = Servers::default();
        servers.open_editor(Some(&original), &Preferences::default());
        servers.editor.name = TextEdit::new("Documentation");
        servers.submit_editor(&prefs, false, None);
        let other = json!({"id":"other","baseUrl":"https://other.example"});
        http.accept()
            .await
            .reply(200, json!({"remoteServers":[original, other]}))
            .await;
        let patch = http.accept().await;
        assert_eq!(patch.body["remoteServers"][0]["name"], "Documentation");
        assert_eq!(patch.body["remoteServers"][1]["id"], other["id"]);
        assert_eq!(patch.body["remoteServers"][1]["baseUrl"], other["baseUrl"]);
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn audit_prefs_offline_ssh_rejects_an_invalid_port_before_saving() {
    platform::block_on(async {
        let (_http, prefs, profile) = saved_server_fixture().await;
        let mut servers = Servers::default();
        servers.open_editor(None, &Preferences::default());
        servers.editor.base_url = TextEdit::new(&profile.base_url);
        servers.editor.ssh_host = TextEdit::new("ssh://docs.example:65536");
        servers.submit_editor(&prefs, false, None);
        assert_eq!(servers.editor.error, Some(ServerError::Invalid.error_key()));
        assert!(!servers.busy);
    });
}

#[cfg(not(target_arch = "wasm32"))]
type EditorHarness = (Servers, Rc<std::cell::RefCell<Preferences>>);

#[cfg(not(target_arch = "wasm32"))]
fn editor_runtime(servers: Servers, prefs: Preferences) -> rune::Runtime<EditorHarness> {
    rune::Runtime::new(
        (servers, Rc::new(std::cell::RefCell::new(prefs))),
        |s, cx| {
            crate::strings::with_locale("en", || {
                layout::render(cx, |_| {
                    let mut layers = Vec::new();
                    let body = s.0.view(
                        &s.1,
                        true,
                        true,
                        true,
                        true,
                        true,
                        &mut layers,
                        |s: &mut EditorHarness| &mut s.0,
                    );
                    col().full_width().child(body).children(layers)
                })
            })
        },
        (900.0, 900.0),
        rune::Env::new(false, 1.0),
    )
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn audit_prefs_inline_tls_choice_is_cleared_on_address_edit() {
    let mut prefs = Preferences::default();
    prefs.fixture();
    let origin = "https://studio.example";
    let servers = Servers {
        add_input: TextEdit::new(origin),
        tls_failed_for: Some(origin.into()),
        add_skip_tls: true,
        ..Default::default()
    };
    let mut rt = editor_runtime(servers, prefs);
    rt.frame(0.0);
    assert!(rt.a11y_json().contains("Skip TLS verification"));
    rt.update(|_, tx| tx.focus("servers-add-input", true));
    rt.frame(0.02);
    rt.key(rune::Key::End.into());
    rt.paste(":8443");
    rt.frame(0.02);
    assert_eq!(rt.state.0.add_input.text, "https://studio.example:8443");
    assert!(!rt.a11y_json().contains("Skip TLS verification"));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn enter_in_the_address_field_adds_the_server() {
    let mut prefs = Preferences::default();
    prefs.fixture();
    let servers = Servers {
        add_input: TextEdit::new("https://user:secret@studio.example"),
        ..Default::default()
    };
    let mut rt = editor_runtime(servers, prefs);
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("servers-add-input", true));
    rt.frame(0.02);
    rt.key(rune::Key::Enter.into());
    rt.frame(0.02);
    assert!(rt.state.0.add_error.is_some(), "the address was submitted");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn audit_prefs_manual_ssh_edit_requires_confirmation_for_the_new_target() {
    platform::block_on(async {
        let (_http, prefs, profile) = saved_server_fixture().await;
        let mut servers = Servers::default();
        servers.open_editor(Some(&profile), &Preferences::default());
        servers.editor.ssh_host = TextEdit::new("other");
        servers.submit_editor(&prefs, false, None);
        assert!(servers.editor.confirm_change);
        let mut rt = editor_runtime(servers, prefs);
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus("server-editor-ssh", true));
        rt.frame(0.02);
        rt.key(rune::Key::End.into());
        rt.paste("-2");
        rt.frame(0.02);
        assert_eq!(rt.state.0.editor.ssh_host.text, "other-2");
        rt.update(|s, _| s.0.submit_editor(&s.1.borrow(), false, None));
        assert!(
            !rt.state.0.busy,
            "the confirmation was for a different host"
        );
        assert!(rt.state.0.editor.confirm_change);
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn renaming_a_server_keeps_a_concurrent_destination_change() {
    platform::block_on(async {
        let (http, prefs, original) = saved_server_fixture().await;
        let mut servers = Servers::default();
        servers.open_editor(Some(&original), &Preferences::default());
        servers.editor.name = TextEdit::new("Documentation");
        let mut current = original;
        current.base_url = "https://127.0.0.1:8443".into();
        current.ssh = Some(SshConfig {
            host: "new-docs".into(),
        });
        current.skip_tls_verify = true;
        servers.submit_editor(&prefs, false, None);
        let patch = receive_profile_patch(&http, std::slice::from_ref(&current)).await;
        let saved = &patch.body["remoteServers"][0];
        assert_eq!(saved["name"], "Documentation");
        assert_eq!(saved["baseUrl"], current.base_url);
        assert_eq!(saved["ssh"]["host"], "new-docs");
        assert_eq!(saved["skipTlsVerify"], true);
        let snapshot = patch.body.clone();
        patch.reply(200, snapshot).await;
        assert!(matches!(
            wait(servers.flight.take().unwrap().recv()).await.unwrap(),
            FlightResult::Saved { .. }
        ));
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn removing_a_server_only_forgets_credentials_after_commit() {
    platform::block_on(async {
        let (http, prefs, profile) = saved_server_fixture().await;
        let mut servers = Servers::default();
        for status in [409, 200] {
            servers.busy = false;
            servers.remove_server(profile.clone(), &prefs, None);
            let patch = receive_profile_patch(&http, std::slice::from_ref(&profile)).await;
            assert_eq!(patch.body["remoteServers"], json!([]));
            patch.reply(status, json!({"remoteServers": []})).await;
            if status == 200 {
                let forget = http.accept().await;
                assert!(
                    forget
                        .header
                        .starts_with("POST /api/remote-servers/srv-docs/forget ")
                );
                forget.reply(200, json!({"ok": true})).await;
            }
            let FlightResult::RowRemoved { outcome, .. } =
                wait(servers.flight.take().unwrap().recv()).await.unwrap()
            else {
                panic!("expected removal result");
            };
            assert_eq!(outcome.is_ok(), status == 200);
            http.quiet().await;
        }
    });
}
