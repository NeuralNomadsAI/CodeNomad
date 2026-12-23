use super::*;
use serde_json::json;

fn empty_discord_status() -> Value {
    json!({
        "configured": false,
        "enabled": false,
        "running": false,
        "autoMirrorNewThreads": false,
        "pairedChannels": [],
        "bindings": []
    })
}

fn configured_discord_status(
    enabled: bool,
    auto_mirror: bool,
    default_channel_id: Option<&str>,
    active_pairing: Option<Value>,
    paired_channels: Value,
    bindings: Value,
) -> Value {
    json!({
        "configured": true,
        "enabled": enabled,
        "running": enabled,
        "botId": "111222333444555666",
        "botUsername": "synthetic_discord_bot",
        "maskedToken": "SYNTH:***",
        "autoMirrorNewThreads": auto_mirror,
        "defaultChannelId": default_channel_id,
        "activePairing": active_pairing,
        "pairedChannels": paired_channels,
        "bindings": bindings
    })
}

#[test]
fn discord_configure_token_wipes_field_and_shows_masked_bot() {
    platform::block_on(async {
        let dc_state = Arc::new(Mutex::new(empty_discord_status()));
        let state_ref = dc_state.clone();
        let server = MockServer::start(move |method, path, body| {
            let value = match (method, path) {
                ("GET", "/api/meta") => json!({"listeningMode":"local","localRequest":true}),
                ("GET", "/api/remote-control/status") => json!({"manageable":true}),
                ("GET", "/api/remote-control/devices") => json!({"devices":[]}),
                ("GET", "/api/discord/status") => state_ref.lock().unwrap().clone(),
                ("GET", "/api/direct/threads") => json!({"threads": []}),
                ("PUT", "/api/discord/config") => {
                    let req: Value = serde_json::from_str(body).unwrap();
                    assert_eq!(req["botToken"], "SYNTHETIC_DISCORD_BOT_TOKEN_1234567890");
                    assert_eq!(req["enabled"], true);
                    let next =
                        configured_discord_status(true, false, None, None, json!([]), json!([]));
                    *state_ref.lock().unwrap() = next.clone();
                    next
                }
                _ => return (404, "application/json", "{}".into()),
            };
            (200, "application/json", value.to_string())
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "discord initial status", |s| {
            s.remote.discord.status_loaded()
        })
        .await;

        click(&mut rt, "remote-discord-disclosure");
        assert!(rt.find("remote-discord-portal").is_some());
        rt.update(|s, _| {
            s.remote
                .discord
                .set_token_for_test("SYNTHETIC_DISCORD_BOT_TOKEN_1234567890");
        });
        rt.frame(0.02);
        click(&mut rt, "remote-discord-token-save");
        pump(&mut rt, "discord token saved", |s| {
            s.remote.discord.status_loaded() && s.remote.discord.is_configured_or_enabled()
        })
        .await;

        assert_eq!(rt.state.remote.discord.token_text(), "");
        assert!(rt.find("remote-discord-pair-create").is_some());
        assert!(rt.find("remote-discord-advanced").is_some());
        assert!(rt.find("remote-discord-enabled-switch").is_none());
        click(&mut rt, "remote-discord-advanced");
        assert!(rt.find("remote-discord-enabled-switch").is_some());
    });
}

#[test]
fn discord_pairing_code_create_cancel_and_sse_refresh() {
    platform::block_on(async {
        let dc_state = Arc::new(Mutex::new(configured_discord_status(
            true,
            false,
            None,
            None,
            json!([]),
            json!([]),
        )));
        let state_ref = dc_state.clone();
        let server = MockServer::start(move |method, path, _body| {
            let value = match (method, path) {
                ("GET", "/api/meta") => json!({"listeningMode":"local","localRequest":true}),
                ("GET", "/api/remote-control/status") => json!({"manageable":true}),
                ("GET", "/api/remote-control/devices") => json!({"devices":[]}),
                ("GET", "/api/discord/status") => state_ref.lock().unwrap().clone(),
                ("GET", "/api/direct/threads") => json!({"threads": []}),
                ("POST", "/api/discord/pairing") => {
                    let next = configured_discord_status(
                        true,
                        false,
                        None,
                        Some(json!({"expiresAt": 4102444800000u64, "remainingAttempts": 10})),
                        json!([]),
                        json!([]),
                    );
                    *state_ref.lock().unwrap() = next.clone();
                    json!({
                        "code": "CN-12345-ABCDE",
                        "expiresAt": 4102444800000u64,
                        "status": next
                    })
                }
                ("DELETE", "/api/discord/pairing") => {
                    let next =
                        configured_discord_status(true, false, None, None, json!([]), json!([]));
                    *state_ref.lock().unwrap() = next;
                    return (204, "application/json", String::new());
                }
                _ => return (404, "application/json", "{}".into()),
            };
            (200, "application/json", value.to_string())
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "discord configured", |s| {
            s.remote.discord.status_loaded()
        })
        .await;

        click(&mut rt, "remote-discord-pair-create");
        pump(&mut rt, "discord pairing code created", |s| {
            s.remote.discord.pairing_code_for_test() == Some("CN-12345-ABCDE")
        })
        .await;
        assert!(rt.find("remote-discord-pairing-code").is_some());
        assert!(rt.find("remote-discord-pair-copy").is_some());

        // SSE invalidation picks up a newly paired channel and clears the redeemed code.
        *dc_state.lock().unwrap() = configured_discord_status(
            true,
            false,
            Some("900000000000000001"),
            None,
            json!([{
                "channelId": "900000000000000001",
                "channelType": "dm",
                "name": "Direct DM",
                "pairedByUserId": "800000000000000001",
                "pairedByUsername": "pascal",
                "pairedAt": 1700000000000u64
            }]),
            json!([]),
        );
        rt.update(|s, _| s.shared.borrow().invalidate_discord());
        pump(&mut rt, "discord SSE paired refresh", |s| {
            s.remote.discord.status_loaded() && s.remote.discord.pairing_code_for_test().is_none()
        })
        .await;
        assert!(rt.find("remote-discord-pairing-code").is_none());

        // Creating and cancelling a second pairing challenge clears the active code.
        click(&mut rt, "remote-discord-advanced");
        click(&mut rt, "remote-discord-pair-create");
        pump(&mut rt, "second pairing created", |s| {
            s.remote.discord.pairing_code_for_test() == Some("CN-12345-ABCDE")
        })
        .await;
        click(&mut rt, "remote-discord-pair-cancel");
        pump(&mut rt, "second pairing cancelled", |s| {
            s.remote.discord.status_loaded() && s.remote.discord.pairing_code_for_test().is_none()
        })
        .await;
    });
}

#[test]
fn discord_thread_link_send_test_sse_reconcile_and_unlink() {
    platform::block_on(async {
        let dc_state = Arc::new(Mutex::new(configured_discord_status(
            true,
            true,
            Some("900000000000000001"),
            None,
            json!([
                {
                    "channelId": "900000000000000001",
                    "channelType": "dm",
                    "name": "DM A",
                    "pairedByUserId": "800000000000000001",
                    "pairedAt": 1700000000000u64
                },
                {
                    "channelId": "900000000000000002",
                    "channelType": "guild_text",
                    "name": "private-ops",
                    "pairedByUserId": "800000000000000001",
                    "pairedAt": 1700000000001u64
                }
            ]),
            json!([]),
        )));
        let state_ref = dc_state.clone();
        let server = MockServer::start(move |method, path, body| match (method, path) {
            ("GET", "/api/meta") => (
                200,
                "application/json",
                json!({"listeningMode":"local","localRequest":true}).to_string(),
            ),
            ("GET", "/api/remote-control/status") => (
                200,
                "application/json",
                json!({"manageable":true}).to_string(),
            ),
            ("GET", "/api/remote-control/devices") => {
                (200, "application/json", json!({"devices":[]}).to_string())
            }
            ("GET", "/api/discord/status") => (
                200,
                "application/json",
                state_ref.lock().unwrap().clone().to_string(),
            ),
            ("GET", "/api/direct/threads") => (
                200,
                "application/json",
                json!({"threads": [{
                    "id": "dth_orion_dc",
                    "target": { "sessionId": "ses_dc", "directory": "/tmp/ws" },
                    "title": "Orion",
                    "label": "Orion",
                    "createdAt": 1700000000000u64,
                    "updatedAt": 1700000002000u64,
                    "unreadCount": 0,
                    "needsReply": false,
                    "messageCount": 1
                }]})
                .to_string(),
            ),
            ("PUT", "/api/discord/bindings/dth_orion_dc") => {
                let req: Value = serde_json::from_str(body).unwrap();
                let cid = req["channelId"].as_str().unwrap().to_owned();
                let mut st = state_ref.lock().unwrap();
                st["bindings"] = json!([{
                    "threadId": "dth_orion_dc",
                    "channelId": cid,
                    "createdAt": 1700000003000u64
                }]);
                (200, "application/json", st.clone().to_string())
            }
            ("POST", "/api/discord/test") => {
                let req: Value = serde_json::from_str(body).unwrap();
                let st = state_ref.lock().unwrap();
                let cid = if let Some(tid) = req["threadId"].as_str() {
                    st["bindings"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|b| b["threadId"].as_str() == Some(tid))
                        .unwrap()["channelId"]
                        .as_str()
                        .unwrap()
                        .to_owned()
                } else {
                    st["defaultChannelId"].as_str().unwrap().to_owned()
                };
                (
                    200,
                    "application/json",
                    json!({"ok": true, "channelId": cid, "messageId": "999001"}).to_string(),
                )
            }
            ("DELETE", "/api/discord/bindings/dth_orion_dc") => {
                let mut st = state_ref.lock().unwrap();
                st["bindings"] = json!([]);
                (200, "application/json", st.clone().to_string())
            }
            _ => (404, "application/json", "{}".into()),
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "discord threads loaded", |s| {
            s.remote.discord.status_loaded()
        })
        .await;

        // Default-channel test works when autoMirrorNewThreads is on with no bindings.
        click(&mut rt, "remote-discord-test-default");
        pump(&mut rt, "discord default test sent", |s| {
            s.remote
                .discord
                .test_sent_destination()
                .is_some_and(|d| d.thread_id.is_none() && d.channel_id == "900000000000000001")
        })
        .await;

        // Linking a thread binds to default channel and clears default test receipt.
        click(&mut rt, "remote-discord-thread-link");
        pump(&mut rt, "discord thread linked", |s| {
            s.remote.discord.status_loaded() && s.remote.discord.test_sent_destination().is_none()
        })
        .await;
        assert!(rt.find("remote-discord-test-dth_orion_dc").is_some());

        // Send test to the bound thread.
        click(&mut rt, "remote-discord-test-dth_orion_dc");
        pump(&mut rt, "discord bound test sent", |s| {
            s.remote.discord.test_sent_destination().is_some_and(|d| {
                d.thread_id.as_deref() == Some("dth_orion_dc")
                    && d.channel_id == "900000000000000001"
            })
        })
        .await;

        // SSE rebinding the thread to channel B must clear stale Test message sent.
        dc_state.lock().unwrap()["bindings"] = json!([{
            "threadId": "dth_orion_dc",
            "channelId": "900000000000000002",
            "createdAt": 1700000004000u64
        }]);
        rt.update(|s, _| s.shared.borrow().invalidate_discord());
        pump(
            &mut rt,
            "discord SSE channel change clears test receipt",
            |s| {
                s.remote.discord.status_loaded()
                    && s.remote.discord.test_sent_destination().is_none()
            },
        )
        .await;

        // Unlink restores the unbound picker.
        click(&mut rt, "remote-discord-unlink-dth_orion_dc");
        pump(&mut rt, "discord thread unlinked", |s| {
            s.remote.discord.status_loaded()
        })
        .await;
        assert!(rt.find("remote-discord-thread-link").is_some());
    });
}

#[test]
fn discord_unpair_remove_and_host_only_hidden() {
    platform::block_on(async {
        let dc_state = Arc::new(Mutex::new(configured_discord_status(
            true,
            false,
            Some("900000000000000001"),
            None,
            json!([{
                "channelId": "900000000000000001",
                "channelType": "dm",
                "name": "DM A",
                "pairedByUserId": "800000000000000001",
                "pairedAt": 1700000000000u64
            }]),
            json!([]),
        )));
        let state_ref = dc_state.clone();
        let server = MockServer::start(move |method, path, _body| match (method, path) {
            ("GET", "/api/meta") => (
                200,
                "application/json",
                json!({"listeningMode":"local","localRequest":true}).to_string(),
            ),
            ("GET", "/api/remote-control/status") => (
                200,
                "application/json",
                json!({"manageable":true}).to_string(),
            ),
            ("GET", "/api/remote-control/devices") => {
                (200, "application/json", json!({"devices":[]}).to_string())
            }
            ("GET", "/api/discord/status") => (
                200,
                "application/json",
                state_ref.lock().unwrap().clone().to_string(),
            ),
            ("GET", "/api/direct/threads") => {
                (200, "application/json", json!({"threads": []}).to_string())
            }
            ("DELETE", "/api/discord/channels/900000000000000001") => {
                let next = configured_discord_status(true, false, None, None, json!([]), json!([]));
                *state_ref.lock().unwrap() = next.clone();
                (200, "application/json", next.to_string())
            }
            ("DELETE", "/api/discord/config") => {
                *state_ref.lock().unwrap() = empty_discord_status();
                (204, "application/json", String::new())
            }
            _ => (404, "application/json", "{}".into()),
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "discord loaded", |s| {
            s.remote.discord.status_loaded()
        })
        .await;
        click(&mut rt, "remote-discord-advanced");
        click(&mut rt, "remote-discord-unpair-900000000000000001");
        assert!(
            rt.find("remote-discord-unpair-confirm-900000000000000001")
                .is_some()
        );
        click(&mut rt, "remote-discord-unpair-apply-900000000000000001");
        pump(&mut rt, "discord channel unpaired", |s| {
            s.remote.discord.status_loaded()
        })
        .await;
        assert!(
            rt.find("remote-discord-unpair-900000000000000001")
                .is_none()
        );

        click(&mut rt, "remote-discord-delete-open");
        assert!(rt.find("remote-discord-delete-confirm").is_some());
        click(&mut rt, "remote-discord-delete-apply");
        pump(&mut rt, "discord bot removed", |s| {
            s.remote.discord.status_loaded() && !s.remote.discord.is_configured_or_enabled()
        })
        .await;

        // Remote host-only 403 hides Discord disclosure completely.
        let remote_server = MockServer::start(move |method, path, _body| match (method, path) {
            ("GET", "/api/meta") => (
                200,
                "application/json",
                json!({"listeningMode":"local","localRequest":false}).to_string(),
            ),
            ("GET", "/api/remote-control/status") => (
                200,
                "application/json",
                json!({"manageable":false}).to_string(),
            ),
            ("GET", "/api/discord/status") => (403, "application/json", "{}".into()),
            _ => (404, "application/json", "{}".into()),
        })
        .await;
        let mut remote_rt = new_runtime(&remote_server.base);
        pump(&mut remote_rt, "discord hidden on 403", |s| {
            s.remote.discord.is_hidden()
        })
        .await;
        assert!(remote_rt.find("remote-discord-disclosure").is_none());
        assert!(remote_rt.state.remote.discord.visible_error().is_none());
    });
}
