use super::*;
use crate::settings::opencode::remote::{ServersSupport, Target};
use serde_json::json;
use std::time::Instant;

const PROOF: &str =
    "X-CodeNomad-Backend-Authority: AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\r\n";

async fn pump_saved(rt: &mut Runtime<Harness>, label: &str, until: impl Fn(&Harness) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        rt.update(|s, _| {
            let prefs = s.shared.borrow();
            s.remote
                .poll_bridges(&prefs, ServersSupport::Usable, &s.wake);
        });
        rt.frame(0.02);
        if until(&rt.state) {
            rt.frame(1.0);
            return;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    panic!("condition '{label}' did not settle in time");
}

fn telegram_status(pairing: bool, chats: Value) -> Value {
    json!({
        "configured": true,
        "enabled": true,
        "running": true,
        "botId": 123456789,
        "botUsername": "synthetic_bot",
        "maskedToken": "123456789:***",
        "autoMirrorNewThreads": false,
        "defaultChatId": null,
        "activePairing": pairing
            .then(|| json!({"expiresAt": 4102444800000u64, "remainingAttempts": 10})),
        "pairedChats": chats,
        "bindings": []
    })
}

#[test]
fn a_saved_server_shows_its_bridges_and_notices_a_redeemed_code() {
    platform::block_on(async {
        let telegram = Arc::new(Mutex::new(telegram_status(false, json!([]))));
        let state = telegram.clone();
        let server = MockServer::start_with_headers(PROOF, move |method, path, _| {
            let relayed = path.strip_prefix("/api/backends/studio");
            let value = match (method.as_str(), relayed.unwrap_or(&path)) {
                (_, "/api/telegram/status" | "/api/discord/status" | "/api/slack/status")
                    if relayed.is_none() =>
                {
                    None
                }
                ("GET", "/api/meta") => Some(json!({
                    "apiContract": 1,
                    "serverId": if relayed.is_some() { "srv-studio" } else { "srv-host" },
                    "capabilities": []
                })),
                ("GET", "/api/remote-control/status") => Some(json!({"manageable": false})),
                ("GET", "/api/telegram/status") => Some(state.lock().unwrap().clone()),
                ("GET", "/api/discord/status") => Some(json!({
                    "configured": false, "enabled": false, "running": false,
                    "autoMirrorNewThreads": false, "pairedChannels": [], "bindings": []
                })),
                ("GET", "/api/slack/status") => Some(json!({
                    "configured": false, "enabled": false, "running": false,
                    "autoMirrorNewThreads": false, "pairedChannels": [], "bindings": []
                })),
                ("GET", "/api/direct/threads") => Some(json!({"threads": []})),
                ("POST", "/api/telegram/pairing") if relayed.is_some() => {
                    let next = telegram_status(true, json!([]));
                    *state.lock().unwrap() = next.clone();
                    Some(json!({
                        "code": "CN-SYNTH-00001", "expiresAt": 4102444800000u64, "status": next
                    }))
                }
                _ => None,
            };
            std::future::ready(match value {
                Some(value) => (200, "application/json", value.to_string()),
                None => (404, "application/json", "{}".into()),
            })
        })
        .await;

        let mut rt = chat_runtime(&server.base);
        rt.update(|s, _| {
            let mut prefs = s.shared.borrow_mut();
            prefs.fixture_config_doc(json!({"settings": {"locale": "en", "multiBackend": true}}));
            prefs.fixture_state(json!({"remoteServers": [{
                "id": "studio", "name": "Studio",
                "baseUrl": "https://studio.example:9898", "skipTlsVerify": false
            }]}));
        });
        pump_saved(&mut rt, "host has no bridges", |s| {
            s.remote.telegram.is_hidden()
        })
        .await;
        rt.update(|s, _| {
            let prefs = s.shared.borrow();
            s.remote
                .server
                .preselect(&prefs, Target::Remote("studio".into()));
        });
        pump_saved(&mut rt, "saved server bridges", |s| {
            s.remote.telegram.status_loaded()
                && s.remote.discord.status_loaded()
                && s.remote.slack.status_loaded()
        })
        .await;
        for bridge in ["telegram", "discord", "slack"] {
            assert!(
                rt.find(&format!("remote-{bridge}-disclosure")).is_some(),
                "{bridge} card"
            );
        }

        click(&mut rt, "remote-telegram-pair-create");
        pump_saved(&mut rt, "code issued by the saved server", |s| {
            s.remote.telegram.pairing_code_for_test() == Some("CN-SYNTH-00001")
        })
        .await;

        // The user sends the code in Telegram: no event reaches this window.
        *telegram.lock().unwrap() = telegram_status(
            false,
            json!([{
                "chatId": 99001, "chatType": "private", "title": "Synthetic User",
                "username": "synth_user", "pairedByUserId": 99001,
                "pairedAt": 1700000000000u64
            }]),
        );
        pump_saved(&mut rt, "redeemed code noticed", |s| {
            s.remote.telegram.status_loaded() && s.remote.telegram.pairing_code_for_test().is_none()
        })
        .await;
    });
}

#[test]
fn bridges_recover_from_a_failed_read_when_the_connection_is_verified_again() {
    platform::block_on(async {
        #[derive(Clone, Copy, PartialEq)]
        enum Phase {
            Failing,
            Dropped,
            Back,
        }
        let phase = Arc::new(Mutex::new(Phase::Failing));
        let state = phase.clone();
        let server = MockServer::start(move |method, path, _| {
            let phase = *state.lock().unwrap();
            let bridge = path.ends_with("/status") && path != "/api/remote-control/status";
            let (code, body) = match (method, path) {
                ("GET", "/api/meta") if phase == Phase::Dropped => (200, json!({})),
                ("GET", "/api/meta") => (
                    200,
                    json!({"serverId": "host", "apiContract": 1, "capabilities": []}),
                ),
                ("GET", "/api/remote-control/status") => (200, json!({"manageable": false})),
                ("GET", "/api/telegram/status") if phase == Phase::Back => {
                    (200, telegram_status(false, json!([])))
                }
                ("GET", _) if bridge && phase == Phase::Back => (
                    200,
                    json!({
                        "configured": false, "enabled": false, "running": false,
                        "autoMirrorNewThreads": false, "pairedChannels": [], "bindings": []
                    }),
                ),
                ("GET", _) if bridge => (503, json!({})),
                ("GET", "/api/direct/threads") => (200, json!({"threads": []})),
                _ => (404, json!({})),
            };
            (code, "application/json", body.to_string())
        })
        .await;
        let mut rt = chat_runtime(&server.base);
        let backend = rt.state.shared.borrow().backend.clone().unwrap();
        backend.attest_server().await.unwrap();
        pump_saved(&mut rt, "bridge reads failed", |s| {
            s.remote.telegram.visible_error().is_some()
                && s.remote.discord.visible_error().is_some()
                && s.remote.slack.visible_error().is_some()
        })
        .await;

        *phase.lock().unwrap() = Phase::Dropped;
        let before = backend.client.drop_generation();
        assert!(backend.server_id().await.is_err());
        assert_ne!(before, backend.client.drop_generation());
        pump_saved(&mut rt, "bridges wait for the connection", |s| {
            !s.remote.telegram.busy() && !s.remote.discord.busy() && !s.remote.slack.busy()
        })
        .await;
        *phase.lock().unwrap() = Phase::Back;
        backend.attest_server().await.unwrap();
        pump_saved(&mut rt, "bridges loaded again", |s| {
            s.remote.telegram.status_loaded()
                && s.remote.discord.status_loaded()
                && s.remote.slack.status_loaded()
        })
        .await;
    });
}

#[test]
fn a_server_that_stops_confirming_itself_is_not_asked_forever() {
    platform::block_on(async {
        let failing = Arc::new(Mutex::new(false));
        let state = failing.clone();
        let server = MockServer::start(move |method, path, _| {
            let (code, body) = match (method, path) {
                ("GET", "/api/meta") if *state.lock().unwrap() => (503, json!({})),
                ("GET", "/api/meta") => (
                    200,
                    json!({"serverId": "host", "apiContract": 1, "capabilities": []}),
                ),
                ("GET", "/api/remote-control/status") => (200, json!({"manageable": false})),
                _ => (404, json!({})),
            };
            (code, "application/json", body.to_string())
        })
        .await;
        let mut rt = chat_runtime(&server.base);
        let backend = rt.state.shared.borrow().backend.clone().unwrap();
        backend.attest_server().await.unwrap();
        *failing.lock().unwrap() = true;
        pump_saved(&mut rt, "bridge reads failed", |s| {
            s.remote.telegram.visible_error().is_some()
                && s.remote.discord.visible_error().is_some()
                && s.remote.slack.visible_error().is_some()
        })
        .await;
        for _ in 0..10 {
            pump_saved(&mut rt, "bridges stay idle", |s| {
                assert!(!s.remote.telegram.busy());
                assert!(!s.remote.discord.busy() && !s.remote.slack.busy());
                true
            })
            .await;
        }
    });
}

#[test]
fn a_paired_browser_manages_bridges_without_host_controls() {
    platform::block_on(async {
        let server = MockServer::start(|method, path, _| {
            let body = match (method, path) {
                ("GET", "/api/meta") => json!({
                    "serverId": "tunnel-host", "apiContract": 1, "localRequest": false,
                    "capabilities": ["remote-control", "device-approval"]
                }),
                ("GET", "/api/telegram/status") => telegram_status(false, json!([])),
                ("POST", "/api/telegram/pairing") => json!({
                    "code": "CN-SYNTH-00002", "expiresAt": 4102444800000u64,
                    "status": telegram_status(true, json!([]))
                }),
                ("GET", "/api/direct/threads") => json!({"threads": []}),
                _ => json!({}),
            };
            (200, "application/json", body.to_string())
        })
        .await;
        let backend = Backend::unauthenticated(&server.base).unwrap();
        backend.attest_server().await.unwrap();
        let mut rt = crate::settings::web_tests::inline_runtime((1150.0, 2400.0));
        rt.update(|s, _| {
            s.settings.web.browser_host_gate = true;
            let mut prefs = s.settings.shared.borrow_mut();
            prefs.bind(Some(backend));
            prefs.main_wake = Some(s.wake.clone());
            drop(prefs);
            let chat = crate::settings::responsive::Section::Conversation;
            crate::settings::web::open_section(s, chat);
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut clicked = false;
        while rt
            .state
            .settings
            .web
            .remote
            .telegram
            .pairing_code_for_test()
            != Some("CN-SYNTH-00002")
        {
            assert!(
                Instant::now() < deadline,
                "bridge unusable, clicked: {clicked}"
            );
            rt.update(|s, _| {
                let mut prefs = s.settings.shared.borrow_mut();
                prefs.poll();
                s.settings.web.poll(&mut prefs, &s.wake, true);
            });
            rt.frame(0.02);
            if !clicked && rt.find("remote-telegram-pair-create").is_some() {
                rt.frame(1.0);
                click(&mut rt, "remote-telegram-pair-create");
                clicked = true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(rt.find("remote-control-start").is_none());
        assert!(
            !server
                .log
                .lock()
                .unwrap()
                .iter()
                .any(|(_, path, _)| path == "/api/remote-control/status")
        );
    });
}
