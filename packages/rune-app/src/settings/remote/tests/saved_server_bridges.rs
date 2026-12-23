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
                .poll_with_servers(&prefs, ServersSupport::Usable, &s.wake);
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

        let mut rt = new_runtime(&server.base);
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
