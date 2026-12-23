use super::*;
use serde_json::json;

fn empty_slack_status() -> Value {
    json!({
        "configured": false,
        "enabled": false,
        "running": false,
        "autoMirrorNewThreads": false,
        "pairedChannels": [],
        "bindings": []
    })
}

fn configured_slack_status(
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
        "teamId": "T01SYNTHETIC",
        "teamName": "Synthetic Workspace",
        "botUserId": "U01BOT",
        "botId": "B01BOT",
        "maskedBotToken": "xoxb-***",
        "maskedAppToken": "xapp-***",
        "autoMirrorNewThreads": auto_mirror,
        "defaultChannelId": default_channel_id,
        "activePairing": active_pairing,
        "pairedChannels": paired_channels,
        "bindings": bindings
    })
}

#[test]
fn slack_configure_dual_tokens_wipes_fields_and_allows_partial_rotation() {
    platform::block_on(async {
        let sl_state = Arc::new(Mutex::new(empty_slack_status()));
        let state_ref = sl_state.clone();
        let put_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let put_ref = put_count.clone();
        let server = MockServer::start(move |method, path, body| {
            let value = match (method, path) {
                ("GET", "/api/meta") => json!({"listeningMode":"local","localRequest":true}),
                ("GET", "/api/remote-control/status") => json!({"manageable":true}),
                ("GET", "/api/remote-control/devices") => json!({"devices":[]}),
                ("GET", "/api/slack/status") => state_ref.lock().unwrap().clone(),
                ("GET", "/api/direct/threads") => json!({"threads": []}),
                ("PUT", "/api/slack/config") => {
                    let n = put_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let req: Value = serde_json::from_str(body).unwrap();
                    if n == 0 {
                        assert_eq!(req["botToken"], "xoxb-synthetic-bot-token");
                        assert_eq!(req["appToken"], "xapp-1-synthetic-app-token");
                        assert_eq!(req["enabled"], true);
                    } else {
                        assert_eq!(req["botToken"], "xoxb-rotated-bot-token");
                        assert!(req.get("appToken").is_none());
                    }
                    let next =
                        configured_slack_status(true, false, None, None, json!([]), json!([]));
                    *state_ref.lock().unwrap() = next.clone();
                    next
                }
                _ => return (404, "application/json", "{}".into()),
            };
            (200, "application/json", value.to_string())
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "slack initial status", |s| {
            s.remote.slack.status_loaded()
        })
        .await;

        click(&mut rt, "remote-slack-disclosure");
        assert!(rt.find("remote-slack-portal").is_some());

        // Missing app token on first setup is rejected locally before any PUT.
        rt.update(|s, _| {
            s.remote
                .slack
                .set_tokens_for_test("xoxb-synthetic-bot-token", "");
        });
        rt.frame(0.02);
        click(&mut rt, "remote-slack-token-save");
        assert_eq!(put_count.load(std::sync::atomic::Ordering::SeqCst), 0);

        // Providing both tokens saves and wipes both inputs.
        rt.update(|s, _| {
            s.remote
                .slack
                .set_tokens_for_test("xoxb-synthetic-bot-token", "xapp-1-synthetic-app-token");
        });
        rt.frame(0.02);
        click(&mut rt, "remote-slack-token-save");
        pump(&mut rt, "slack tokens saved", |s| {
            s.remote.slack.status_loaded() && s.remote.slack.is_configured_or_enabled()
        })
        .await;

        assert_eq!(
            rt.state.remote.slack.token_texts(),
            (String::new(), String::new())
        );
        assert!(rt.find("remote-slack-pair-create").is_some());
        assert!(rt.find("remote-slack-advanced").is_some());
        assert!(rt.find("remote-slack-enabled-switch").is_none());

        // Opening Advanced -> Replace tokens allows rotating only bot token.
        click(&mut rt, "remote-slack-advanced");
        click(&mut rt, "remote-slack-token-toggle");
        rt.update(|s, _| {
            s.remote
                .slack
                .set_tokens_for_test("xoxb-rotated-bot-token", "");
        });
        rt.frame(0.02);
        click(&mut rt, "remote-slack-token-save");
        pump(&mut rt, "slack partial rotation saved", |s| {
            s.remote.slack.status_loaded()
                && put_count.load(std::sync::atomic::Ordering::SeqCst) == 2
        })
        .await;
        assert_eq!(
            rt.state.remote.slack.token_texts(),
            (String::new(), String::new())
        );
    });
}

#[test]
fn slack_pairing_code_create_cancel_and_sse_refresh() {
    platform::block_on(async {
        let sl_state = Arc::new(Mutex::new(configured_slack_status(
            true,
            false,
            None,
            None,
            json!([]),
            json!([]),
        )));
        let state_ref = sl_state.clone();
        let server = MockServer::start(move |method, path, _body| {
            let value = match (method, path) {
                ("GET", "/api/meta") => json!({"listeningMode":"local","localRequest":true}),
                ("GET", "/api/remote-control/status") => json!({"manageable":true}),
                ("GET", "/api/remote-control/devices") => json!({"devices":[]}),
                ("GET", "/api/slack/status") => state_ref.lock().unwrap().clone(),
                ("GET", "/api/direct/threads") => json!({"threads": []}),
                ("POST", "/api/slack/pairing") => {
                    let next = configured_slack_status(
                        true,
                        false,
                        None,
                        Some(json!({"expiresAt": 4102444800000u64, "remainingAttempts": 10})),
                        json!([]),
                        json!([]),
                    );
                    *state_ref.lock().unwrap() = next.clone();
                    json!({
                        "code": "CN-54321-ZYXWV",
                        "expiresAt": 4102444800000u64,
                        "status": next
                    })
                }
                ("DELETE", "/api/slack/pairing") => {
                    let next =
                        configured_slack_status(true, false, None, None, json!([]), json!([]));
                    *state_ref.lock().unwrap() = next;
                    return (204, "application/json", String::new());
                }
                _ => return (404, "application/json", "{}".into()),
            };
            (200, "application/json", value.to_string())
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "slack configured", |s| {
            s.remote.slack.status_loaded()
        })
        .await;

        click(&mut rt, "remote-slack-pair-create");
        pump(&mut rt, "slack pairing code created", |s| {
            s.remote.slack.pairing_code_for_test() == Some("CN-54321-ZYXWV")
        })
        .await;
        assert!(rt.find("remote-slack-pairing-code").is_some());
        assert!(rt.find("remote-slack-pair-copy").is_some());

        *sl_state.lock().unwrap() = configured_slack_status(
            true,
            false,
            Some("D01DIRECT01"),
            None,
            json!([{
                "channelId": "D01DIRECT01",
                "teamId": "T01SYNTHETIC",
                "teamName": "Synthetic Workspace",
                "pairedByUserId": "U01PASCAL",
                "label": "Pascal DM",
                "pairedAt": 1700000000000u64
            }]),
            json!([]),
        );
        rt.update(|s, _| s.shared.borrow().invalidate_slack());
        pump(&mut rt, "slack SSE paired refresh", |s| {
            s.remote.slack.status_loaded() && s.remote.slack.pairing_code_for_test().is_none()
        })
        .await;
        assert!(rt.find("remote-slack-pairing-code").is_none());

        click(&mut rt, "remote-slack-advanced");
        click(&mut rt, "remote-slack-pair-create");
        pump(&mut rt, "second slack pairing created", |s| {
            s.remote.slack.pairing_code_for_test() == Some("CN-54321-ZYXWV")
        })
        .await;
        click(&mut rt, "remote-slack-pair-cancel");
        pump(&mut rt, "second slack pairing cancelled", |s| {
            s.remote.slack.status_loaded() && s.remote.slack.pairing_code_for_test().is_none()
        })
        .await;
    });
}

#[test]
fn slack_thread_link_send_test_sse_reconcile_and_unlink() {
    platform::block_on(async {
        let sl_state = Arc::new(Mutex::new(configured_slack_status(
            true,
            true,
            Some("D01DIRECT01"),
            None,
            json!([{
                "channelId": "D01DIRECT01",
                "teamId": "T01SYNTHETIC",
                "teamName": "Synthetic Workspace",
                "pairedByUserId": "U01PASCAL",
                "label": "Pascal DM",
                "pairedAt": 1700000000000u64
            }]),
            json!([]),
        )));
        let state_ref = sl_state.clone();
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
            ("GET", "/api/slack/status") => (
                200,
                "application/json",
                state_ref.lock().unwrap().clone().to_string(),
            ),
            ("GET", "/api/direct/threads") => (
                200,
                "application/json",
                json!({"threads": [{
                    "id": "dth_orion_sl",
                    "target": { "sessionId": "ses_sl", "directory": "/tmp/ws" },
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
            ("PUT", "/api/slack/bindings/dth_orion_sl") => {
                let req: Value = serde_json::from_str(body).unwrap();
                assert_eq!(req["channelId"], "D01DIRECT01");
                assert_eq!(req["createThread"], true);
                let mut st = state_ref.lock().unwrap();
                st["bindings"] = json!([{
                    "threadId": "dth_orion_sl",
                    "channelId": "D01DIRECT01",
                    "threadTs": "1700000003.000100",
                    "threadLabel": "Orion",
                    "createdAt": 1700000003000u64
                }]);
                (200, "application/json", st.clone().to_string())
            }
            ("POST", "/api/slack/test") => {
                let req: Value = serde_json::from_str(body).unwrap();
                let st = state_ref.lock().unwrap();
                if let Some(tid) = req["threadId"].as_str() {
                    let binding = st["bindings"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|b| b["threadId"].as_str() == Some(tid))
                        .unwrap();
                    (
                        200,
                        "application/json",
                        json!({
                            "ok": true,
                            "channelId": binding["channelId"],
                            "threadTs": binding["threadTs"],
                            "messageTs": "1700000005.000200"
                        })
                        .to_string(),
                    )
                } else {
                    (
                        200,
                        "application/json",
                        json!({
                            "ok": true,
                            "channelId": st["defaultChannelId"],
                            "threadTs": null,
                            "messageTs": "1700000005.000100"
                        })
                        .to_string(),
                    )
                }
            }
            ("DELETE", "/api/slack/bindings/dth_orion_sl") => {
                let mut st = state_ref.lock().unwrap();
                st["bindings"] = json!([]);
                (200, "application/json", st.clone().to_string())
            }
            _ => (404, "application/json", "{}".into()),
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "slack threads loaded", |s| {
            s.remote.slack.status_loaded()
        })
        .await;

        // Default-channel test works when autoMirrorNewThreads is on with no bindings.
        click(&mut rt, "remote-slack-test-default");
        pump(&mut rt, "slack default test sent", |s| {
            s.remote.slack.test_sent_destination().is_some_and(|d| {
                d.thread_id.is_none() && d.channel_id == "D01DIRECT01" && d.thread_ts.is_none()
            })
        })
        .await;

        // Linking with Create dedicated Slack thread (default on) binds and clears default test receipt.
        assert!(rt.find("remote-slack-create-thread-switch").is_some());
        click(&mut rt, "remote-slack-thread-link");
        pump(&mut rt, "slack thread linked", |s| {
            s.remote.slack.status_loaded() && s.remote.slack.test_sent_destination().is_none()
        })
        .await;
        assert!(rt.find("remote-slack-test-dth_orion_sl").is_some());

        // Send test to the bound Slack thread.
        click(&mut rt, "remote-slack-test-dth_orion_sl");
        pump(&mut rt, "slack bound test sent", |s| {
            s.remote.slack.test_sent_destination().is_some_and(|d| {
                d.thread_id.as_deref() == Some("dth_orion_sl")
                    && d.thread_ts.as_deref() == Some("1700000003.000100")
            })
        })
        .await;

        // SSE changing threadTs clears the stale Test message sent indicator.
        sl_state.lock().unwrap()["bindings"] = json!([{
            "threadId": "dth_orion_sl",
            "channelId": "D01DIRECT01",
            "threadTs": "1700000099.000900",
            "threadLabel": "Orion v2",
            "createdAt": 1700000099000u64
        }]);
        rt.update(|s, _| s.shared.borrow().invalidate_slack());
        pump(
            &mut rt,
            "slack SSE threadTs change clears test receipt",
            |s| s.remote.slack.status_loaded() && s.remote.slack.test_sent_destination().is_none(),
        )
        .await;

        click(&mut rt, "remote-slack-unlink-dth_orion_sl");
        pump(&mut rt, "slack thread unlinked", |s| {
            s.remote.slack.status_loaded()
        })
        .await;
        assert!(rt.find("remote-slack-thread-link").is_some());
    });
}

#[test]
fn slack_unpair_remove_and_host_only_hidden() {
    platform::block_on(async {
        let sl_state = Arc::new(Mutex::new(configured_slack_status(
            true,
            false,
            Some("D01DIRECT01"),
            None,
            json!([{
                "channelId": "D01DIRECT01",
                "teamId": "T01SYNTHETIC",
                "teamName": "Synthetic Workspace",
                "pairedByUserId": "U01PASCAL",
                "label": "Pascal DM",
                "pairedAt": 1700000000000u64
            }]),
            json!([]),
        )));
        let state_ref = sl_state.clone();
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
            ("GET", "/api/slack/status") => (
                200,
                "application/json",
                state_ref.lock().unwrap().clone().to_string(),
            ),
            ("GET", "/api/direct/threads") => {
                (200, "application/json", json!({"threads": []}).to_string())
            }
            ("DELETE", "/api/slack/channels/D01DIRECT01") => {
                let next = configured_slack_status(true, false, None, None, json!([]), json!([]));
                *state_ref.lock().unwrap() = next.clone();
                (200, "application/json", next.to_string())
            }
            ("DELETE", "/api/slack/config") => {
                *state_ref.lock().unwrap() = empty_slack_status();
                (204, "application/json", String::new())
            }
            _ => (404, "application/json", "{}".into()),
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "slack loaded", |s| s.remote.slack.status_loaded()).await;
        click(&mut rt, "remote-slack-advanced");
        click(&mut rt, "remote-slack-unpair-D01DIRECT01");
        assert!(rt.find("remote-slack-unpair-confirm-D01DIRECT01").is_some());
        click(&mut rt, "remote-slack-unpair-apply-D01DIRECT01");
        pump(&mut rt, "slack DM unpaired", |s| {
            s.remote.slack.status_loaded()
        })
        .await;
        assert!(rt.find("remote-slack-unpair-D01DIRECT01").is_none());

        click(&mut rt, "remote-slack-delete-open");
        assert!(rt.find("remote-slack-delete-confirm").is_some());
        click(&mut rt, "remote-slack-delete-apply");
        pump(&mut rt, "slack app removed", |s| {
            s.remote.slack.status_loaded() && !s.remote.slack.is_configured_or_enabled()
        })
        .await;

        // Remote host-only 403 hides Slack disclosure completely.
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
            ("GET", "/api/slack/status") => (403, "application/json", "{}".into()),
            _ => (404, "application/json", "{}".into()),
        })
        .await;
        let mut remote_rt = new_runtime(&remote_server.base);
        pump(&mut remote_rt, "slack hidden on 403", |s| {
            s.remote.slack.is_hidden()
        })
        .await;
        assert!(remote_rt.find("remote-slack-disclosure").is_none());
        assert!(remote_rt.state.remote.slack.visible_error().is_none());
    });
}
