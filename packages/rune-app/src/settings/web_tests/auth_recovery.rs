use super::super::web::{open, pairing_required};
use super::{click_key, inline_runtime, press_escape};

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn inline_panel_suspends_during_launcher_auth_recovery_and_preserves_dirty_draft() {
    let mut rt = inline_runtime((411.0, 890.0));
    rt.state.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
    rt.update(|s, _| open(s));
    rt.frame(0.02);
    click_key(&mut rt, "palette-new");
    assert!(rt.state.settings.web.shown());
    assert!(rt.state.settings.web.general.dirty());
    assert!(rt.find("embedded-preferences").is_some());

    // Launcher session expiry suspends the modal so sign-in underneath receives focus,
    // without closing Settings or discarding its unsaved palette draft.
    rt.update(|s, _| {
        s.screen
            .launcher_mut()
            .expect("launcher active")
            .authentication_required = true;
        let paired = !pairing_required(s);
        let mut prefs = s.settings.shared.borrow_mut();
        let _ = s.settings.web.poll(&mut prefs, &s.wake, paired);
    });
    rt.frame(0.02);
    assert!(pairing_required(&rt.state));
    assert!(rt.find("embedded-preferences").is_none());
    assert!(rt.state.settings.web.shown());
    assert!(rt.state.settings.web.general.dirty());

    // Once sign-in succeeds, Settings returns with the unsaved draft intact.
    rt.update(|s, _| {
        s.screen
            .launcher_mut()
            .expect("launcher active")
            .authentication_required = false;
    });
    rt.frame(0.02);
    assert!(!pairing_required(&rt.state));
    assert!(rt.find("embedded-preferences").is_some());
    assert!(rt.state.settings.web.general.dirty());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn inline_panel_allows_direct_auth_recovery_above_settings_without_losing_draft() {
    let mut rt = inline_runtime((411.0, 890.0));
    rt.update(|s, _| open(s));
    rt.frame(0.02);
    click_key(&mut rt, "palette-new");
    assert!(rt.state.settings.web.shown());
    assert!(rt.state.settings.web.general.dirty());

    // Direct sign-in recovery appears above the open Settings modal without discarding drafts.
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    rt.update(move |s, _| {
        crate::chat::authentication::expired(
            s,
            codenomad_client::transport::Authentication {
                backend,
                confirmed: true,
            },
        );
    });
    rt.frame(0.02);

    assert!(rt.state.settings.web.shown());
    assert!(rt.state.settings.web.general.dirty());
    assert!(rt.find("embedded-preferences").is_some());
    assert!(rt.find("direct-recovery-dialog").is_some());
    let elements = rt.elements();
    let settings_idx = elements
        .iter()
        .position(|n| n.key.as_deref() == Some("embedded-preferences"))
        .expect("embedded-preferences mounted");
    let auth_idx = elements
        .iter()
        .position(|n| n.key.as_deref() == Some("direct-recovery-dialog"))
        .expect("direct-recovery-dialog mounted");
    assert!(
        auth_idx > settings_idx,
        "direct-recovery-dialog ({auth_idx}) must render above embedded-preferences ({settings_idx})"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn voice_auth_suspension_clears_keys_and_implicit_url_pins_while_keeping_explicit_drafts() {
    let mut rt = inline_runtime((411.0, 890.0));
    let mut launcher = crate::launcher::Launcher::fixture();
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    launcher.connection = Some(backend.clone());
    rt.state.screen = crate::screen::Screen::Launcher(Box::new(launcher));
    rt.state.settings.shared.borrow_mut().bind(Some(backend));
    rt.update(|s, _| open(s));
    rt.frame(0.02);

    // Seed an unedited server-synced `shared_base_url`, an explicit non-secret edit (`tts_voice`),
    // an API key that creates an implicit pin on `shared_base_url`, and an explicitly edited
    // `stt_base_url`.
    {
        let mut prefs = rt.state.settings.shared.borrow_mut();
        prefs.fixture_server(serde_json::json!({
            "speech": {
                "baseUrl": "https://old.example/v1",
                "ttsVoice": "alloy"
            }
        }));
        rt.state
            .settings
            .web
            .speech
            .poll(&mut prefs, &rt.state.wake, true);
    }
    {
        let speech = &mut rt.state.settings.web.speech;
        assert_eq!(
            speech.drafts.shared_base_url.edit.text,
            "https://old.example/v1"
        );
        speech.drafts.tts_voice.edit = rune::TextEdit::new("nova");
        speech
            .drafts
            .on_text_change(super::super::speech::TextField::TtsVoice);
        speech.drafts.shared_key.edit = rune::TextEdit::new("sk-secret-token");
        speech
            .drafts
            .on_key_change(super::super::speech::Direction::Shared);
        speech.drafts.stt_base_url.edit = rune::TextEdit::new("https://custom-stt.example/v1");
        speech
            .drafts
            .on_text_change(super::super::speech::TextField::SttBaseUrl);
    }

    // Trigger launcher authentication recovery (`!paired`).
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = true;
        }
        let paired = !pairing_required(s);
        assert!(!paired);
        let mut prefs = s.settings.shared.borrow_mut();
        s.settings.web.poll(&mut prefs, &s.wake, paired);
    });

    assert!(
        rt.state
            .settings
            .web
            .speech
            .drafts
            .shared_key
            .edit
            .text
            .is_empty(),
        "API key draft must be cleared on auth suspension"
    );
    assert_eq!(
        rt.state.settings.web.speech.drafts.tts_voice.edit.text, "nova",
        "explicit non-secret voice draft must survive auth suspension"
    );
    assert_eq!(
        rt.state.settings.web.speech.drafts.stt_base_url.edit.text, "https://custom-stt.example/v1",
        "explicitly edited base URL must survive auth suspension"
    );

    // After re-auth with a new server base URL, the unedited `shared_base_url` must sync to the
    // new URL instead of remaining pinned to the old endpoint.
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = false;
        }
        let mut prefs = s.settings.shared.borrow_mut();
        prefs.fixture_server(serde_json::json!({
            "speech": {
                "baseUrl": "https://new.example/v1",
                "ttsVoice": "alloy"
            }
        }));
        s.settings.web.poll(&mut prefs, &s.wake, true);
    });
    assert_eq!(
        rt.state
            .settings
            .web
            .speech
            .drafts
            .shared_base_url
            .edit
            .text,
        "https://new.example/v1",
        "implicit URL pin must be released on auth suspension so unedited URL tracks server state"
    );
    assert_eq!(
        rt.state.settings.web.speech.drafts.tts_voice.edit.text, "nova",
        "explicit non-secret voice draft must survive re-auth"
    );
    assert_eq!(
        rt.state.settings.web.speech.drafts.stt_base_url.edit.text, "https://custom-stt.example/v1",
        "explicitly edited base URL must survive re-auth"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn home_server_recovery_dismissal_reopens_from_settings_without_touching_saved_server() {
    use std::io::{Read, Write};

    let spawn_meta = |server_id: &'static str| {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(2) {
                let Ok(mut stream) = stream else {
                    break;
                };
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let body = format!(
                    r#"{{"serverId":"{server_id}","apiContract":1,"serverVersion":"1.2.0-dev","capabilities":["sidecars"],"localRequest":true}}"#
                );
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        format!("http://{addr}/")
    };
    let home_url = spawn_meta("srv-home-a");
    let saved_url = spawn_meta("srv-saved-b");
    let home_backend = crate::backend::Backend::unauthenticated(&home_url).unwrap();
    let saved_backend = crate::backend::Backend::unauthenticated(&saved_url).unwrap();
    crate::platform::block_on(async {
        home_backend.attest_server().await.unwrap();
        saved_backend.attest_server().await.unwrap();
    });

    let mut rt = inline_runtime((412.0, 915.0));
    rt.state.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
    let (_stream_tx, stream_rx) = codenomad_client::bounded(1);
    rt.update(|s, _| {
        let launcher = s.screen.launcher_mut().unwrap();
        launcher.connection = Some(home_backend.clone());
        launcher.server_id = Some("srv-home-a".into());
        let profile = codenomad_client::settings::servers::RemoteServerProfile {
            id: "saved-b".into(),
            name: "Saved B".into(),
            base_url: saved_url.clone(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        };
        crate::launcher::saved_server::activate(
            launcher,
            Some(crate::launcher::saved_server::Selection::fixture_connected(
                profile,
                saved_backend.clone(),
                "srv-saved-b".into(),
            )),
        );
        // Simulate an active conversation stream on saved server B.
        s.incoming = Some(stream_rx);
        s.conversation_client_id = Some(saved_backend.client_id.clone());
        s.settings
            .shared
            .borrow_mut()
            .bind(Some(home_backend.clone()));
    });

    // Saved server B's conversation stream must NOT suppress home server A's Settings observer.
    assert!(
        !crate::settings::connection::has_conversation_stream_for(&rt.state, &home_backend),
        "conversation on saved server B must not match home server A"
    );
    assert!(
        crate::settings::connection::has_conversation_stream_for(&rt.state, &saved_backend),
        "conversation on saved server B must match saved server B"
    );

    // Home server A expires while browsing saved server B: must NOT ambush saved server B
    // and must NOT renew the input scope (which would dismiss active dialogs/pickers on B).
    let scope_before_expiry = rt.state.input_scope.clone();
    rt.update(|s, tx| {
        s.settings.shared.borrow_mut().require_authentication();
        crate::chat::authentication::expired_home_server(s, home_backend.clone());
        crate::settings::poll(s, tx);
    });
    rt.frame(0.02);
    assert!(
        rt.state.current_scope(&scope_before_expiry),
        "background home expiry must not renew input_scope and interrupt saved server B"
    );
    assert!(
        rt.find("direct-recovery-dialog").is_none(),
        "background home expiry must not ambush a user working on saved server B"
    );

    // Opening Settings exposes the home sign-in banner with the home server origin.
    rt.update(|s, tx| {
        open(s);
        crate::settings::poll(s, tx);
    });
    rt.frame(0.04);
    assert!(
        rt.find("settings-reopen-home-auth").is_some(),
        "Settings must expose an explicit action to open home sign-in"
    );
    assert!(
        rt.find("settings-reopen-home-origin").is_some(),
        "Settings home sign-in banner must identify the home server origin"
    );

    // Clicking the reopen button opens home recovery dialog with the target origin visible,
    // without renewing input_scope (so saved-server pickers/dialogs stay intact).
    let scope_before_reopen = rt.state.input_scope.clone();
    click_key(&mut rt, "settings-reopen-home-auth");
    rt.update(|s, tx| {
        crate::settings::poll(s, tx);
        s.direct_authentication.password = rune::TextEdit::new("typed-secret");
    });
    rt.frame(0.06);
    assert!(
        rt.state.current_scope(&scope_before_reopen),
        "opening home recovery must not renew input_scope and dismiss saved-server UI"
    );
    assert!(
        rt.find("direct-recovery-dialog").is_some(),
        "clicking settings-reopen-home-auth must open home recovery dialog above Settings"
    );
    assert!(
        rt.find("direct-recovery-target").is_some(),
        "home recovery dialog must clearly identify the home server origin"
    );

    // Pressing Escape / Android Back dismisses home recovery and clears credential fields.
    press_escape(&mut rt);
    rt.update(|s, tx| {
        crate::settings::poll(s, tx);
    });
    rt.frame(0.08);
    assert!(rt.find("direct-recovery-dialog").is_none());
    assert!(
        rt.state.direct_authentication.password.text.is_empty(),
        "Back/Escape dismissal must clear credential fields"
    );

    // Reopen again and verify Cancel also clears credentials while keeping saved server B active.
    click_key(&mut rt, "settings-reopen-home-auth");
    rt.update(|s, tx| {
        crate::settings::poll(s, tx);
        s.direct_authentication.password = rune::TextEdit::new("second-secret");
    });
    rt.frame(0.10);
    assert!(rt.find("direct-recovery-dialog").is_some());
    click_key(&mut rt, "direct-recovery-cancel");
    rt.update(|s, tx| {
        crate::settings::poll(s, tx);
    });
    rt.frame(0.12);
    assert!(rt.find("direct-recovery-dialog").is_none());
    assert!(
        rt.state.direct_authentication.password.text.is_empty(),
        "Cancel must clear credential fields"
    );
    assert!(
        rt.state
            .screen
            .launcher()
            .and_then(|l| l.saved_server.as_ref())
            .is_some(),
        "Cancel must keep saved server B active"
    );
}
