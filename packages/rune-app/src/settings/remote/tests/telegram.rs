use super::*;
use serde_json::json;

fn empty_telegram_status() -> Value {
    json!({
        "configured": false,
        "enabled": false,
        "running": false,
        "autoMirrorNewThreads": false,
        "pairedChats": [],
        "bindings": []
    })
}

fn configured_telegram_status(
    enabled: bool,
    auto_mirror: bool,
    default_chat_id: Option<i64>,
    active_pairing: Option<Value>,
    paired_chats: Value,
) -> Value {
    json!({
        "configured": true,
        "enabled": enabled,
        "running": enabled,
        "botId": 123456,
        "botUsername": "synthetic_direct_bot",
        "maskedToken": "123456:***",
        "autoMirrorNewThreads": auto_mirror,
        "defaultChatId": default_chat_id,
        "activePairing": active_pairing,
        "pairedChats": paired_chats,
        "bindings": []
    })
}

#[test]
fn telegram_configure_token_wipes_field_and_shows_masked_bot() {
    platform::block_on(async {
        let tg_state = Arc::new(Mutex::new(empty_telegram_status()));
        let state_ref = tg_state.clone();
        let server = MockServer::start(move |method, path, body| {
            let value = match (method, path) {
                ("GET", "/api/meta") => json!({"listeningMode":"local","localRequest":true}),
                ("GET", "/api/remote-control/status") => json!({"manageable":true}),
                ("GET", "/api/remote-control/devices") => json!({"devices":[]}),
                ("GET", "/api/telegram/status") => state_ref.lock().unwrap().clone(),
                ("PUT", "/api/telegram/config") => {
                    let req: Value = serde_json::from_str(body).unwrap();
                    assert_eq!(req["botToken"], "123456:SYNTHETIC_TEST_TOKEN");
                    assert_eq!(req["enabled"], true);
                    let enabled = req["enabled"].as_bool().unwrap_or(false);
                    let next = configured_telegram_status(enabled, false, None, None, json!([]));
                    *state_ref.lock().unwrap() = next.clone();
                    next
                }
                _ => return (404, "application/json", "{}".into()),
            };
            (200, "application/json", value.to_string())
        })
        .await;

        let mut rt = chat_runtime(&server.base);
        pump(&mut rt, "telegram initial status", |s| {
            s.remote.telegram.status_loaded()
        })
        .await;

        // Open collapsed Telegram disclosure; token form and Open BotFather are immediately ready.
        click(&mut rt, "remote-telegram-disclosure");
        assert!(rt.find("remote-telegram-botfather").is_some());
        rt.update(|s, _| {
            s.remote
                .telegram
                .set_token_for_test("123456:SYNTHETIC_TEST_TOKEN");
        });
        rt.frame(0.02);
        click(&mut rt, "remote-telegram-token-save");
        pump(&mut rt, "telegram token saved", |s| {
            s.remote.telegram.status_loaded() && s.remote.telegram.is_configured_or_enabled()
        })
        .await;

        // Token input must be wiped immediately after save; Step 2 pairing is visible and Advanced is collapsed.
        assert_eq!(rt.state.remote.telegram.token_text(), "");
        assert!(rt.find("remote-telegram-pair-create").is_some());
        assert!(rt.find("remote-telegram-advanced").is_some());
        assert!(rt.find("remote-telegram-enabled-switch").is_none());
        click(&mut rt, "remote-telegram-advanced");
        assert!(rt.find("remote-telegram-enabled-switch").is_some());
    });
}

#[test]
fn telegram_pairing_code_create_cancel_and_sse_refresh() {
    platform::block_on(async {
        let tg_state = Arc::new(Mutex::new(configured_telegram_status(
            true,
            false,
            None,
            None,
            json!([]),
        )));
        let state_ref = tg_state.clone();
        let server = MockServer::start(move |method, path, _body| {
            let value = match (method, path) {
                ("GET", "/api/meta") => json!({"listeningMode":"local","localRequest":true}),
                ("GET", "/api/remote-control/status") => json!({"manageable":true}),
                ("GET", "/api/remote-control/devices") => json!({"devices":[]}),
                ("GET", "/api/telegram/status") => state_ref.lock().unwrap().clone(),
                ("POST", "/api/telegram/pairing") => {
                    let next = configured_telegram_status(
                        true,
                        false,
                        None,
                        Some(json!({"expiresAt": 4102444800000u64, "remainingAttempts": 10})),
                        json!([]),
                    );
                    *state_ref.lock().unwrap() = next.clone();
                    json!({
                        "code": "CN-SYNTH-00001",
                        "expiresAt": 4102444800000u64,
                        "status": next
                    })
                }
                ("DELETE", "/api/telegram/pairing") => {
                    let next = configured_telegram_status(true, false, None, None, json!([]));
                    *state_ref.lock().unwrap() = next;
                    return (204, "application/json", String::new());
                }
                _ => return (404, "application/json", "{}".into()),
            };
            (200, "application/json", value.to_string())
        })
        .await;

        let mut rt = chat_runtime(&server.base);
        pump(&mut rt, "telegram configured", |s| {
            s.remote.telegram.status_loaded()
        })
        .await;

        click(&mut rt, "remote-telegram-pair-create");
        pump(&mut rt, "pairing created", |s| {
            s.remote.telegram.status_loaded()
                && s.remote.telegram.pairing_code_for_test() == Some("CN-SYNTH-00001")
        })
        .await;
        assert!(rt.find("remote-telegram-pairing-code").is_some());
        assert!(rt.find("remote-telegram-pairing-qr").is_some());
        assert!(rt.find("remote-telegram-pair-open").is_some());

        // A newer pairing challenge issued elsewhere supersedes the local plaintext code.
        *tg_state.lock().unwrap() = configured_telegram_status(
            true,
            false,
            None,
            Some(json!({"expiresAt": 4102445400000u64, "remainingAttempts": 10})),
            json!([]),
        );
        rt.update(|s, _| {
            s.shared.borrow().invalidate_telegram();
        });
        pump(
            &mut rt,
            "superseded pairing clears stale plaintext code",
            |s| {
                s.remote.telegram.status_loaded()
                    && s.remote.telegram.pairing_code_for_test().is_none()
            },
        )
        .await;
        assert!(rt.find("remote-telegram-pairing-code").is_none());
        assert!(rt.find("remote-telegram-pairing-preview").is_some());

        // Simulate SSE telegram.statusUpdated after user redeems /pair in Telegram.
        *tg_state.lock().unwrap() = configured_telegram_status(
            true,
            false,
            Some(99001),
            None,
            json!([{
                "chatId": 99001,
                "chatType": "private",
                "title": "Synthetic User",
                "username": "synth_user",
                "pairedByUserId": 99001,
                "pairedAt": 1700000000000u64
            }]),
        );
        rt.update(|s, _| {
            s.shared.borrow().invalidate_telegram();
        });
        pump(
            &mut rt,
            "sse refresh clears pairing code and shows chat",
            |s| {
                s.remote.telegram.status_loaded()
                    && s.remote.telegram.pairing_code_for_test().is_none()
            },
        )
        .await;
        // Once paired, paired chats and additional pairing live inside Advanced.
        click(&mut rt, "remote-telegram-advanced");
        assert!(rt.find("remote-telegram-unpair-99001").is_some());

        // Creating a second code then cancelling clears it cleanly.
        click(&mut rt, "remote-telegram-pair-create");
        pump(&mut rt, "second pairing created", |s| {
            s.remote.telegram.pairing_code_for_test() == Some("CN-SYNTH-00001")
        })
        .await;
        click(&mut rt, "remote-telegram-pair-cancel");
        pump(&mut rt, "pairing cancelled", |s| {
            s.remote.telegram.status_loaded() && s.remote.telegram.pairing_code_for_test().is_none()
        })
        .await;
    });
}

#[test]
fn telegram_toggles_unpair_and_remove_config() {
    platform::block_on(async {
        let tg_state = Arc::new(Mutex::new(configured_telegram_status(
            true,
            false,
            Some(99001),
            None,
            json!([{
                "chatId": 99001,
                "chatType": "private",
                "title": "Synthetic User",
                "pairedByUserId": 99001,
                "pairedAt": 1700000000000u64
            }]),
        )));
        let state_ref = tg_state.clone();
        let server = MockServer::start(move |method, path, body| {
            let value = match (method, path) {
                ("GET", "/api/meta") => json!({"listeningMode":"local","localRequest":true}),
                ("GET", "/api/remote-control/status") => json!({"manageable":true}),
                ("GET", "/api/remote-control/devices") => json!({"devices":[]}),
                ("GET", "/api/telegram/status") => state_ref.lock().unwrap().clone(),
                ("PUT", "/api/telegram/config") => {
                    let req: Value = serde_json::from_str(body).unwrap();
                    let mut st = state_ref.lock().unwrap();
                    if let Some(enabled) = req["enabled"].as_bool() {
                        st["enabled"] = json!(enabled);
                        st["running"] = json!(enabled);
                    }
                    if let Some(auto) = req["autoMirrorNewThreads"].as_bool() {
                        st["autoMirrorNewThreads"] = json!(auto);
                    }
                    st.clone()
                }
                ("DELETE", "/api/telegram/chats/99001") => {
                    let next = configured_telegram_status(true, true, None, None, json!([]));
                    *state_ref.lock().unwrap() = next.clone();
                    next
                }
                ("DELETE", "/api/telegram/config") => {
                    *state_ref.lock().unwrap() = empty_telegram_status();
                    return (204, "application/json", String::new());
                }
                _ => return (404, "application/json", "{}".into()),
            };
            (200, "application/json", value.to_string())
        })
        .await;

        let mut rt = chat_runtime(&server.base);
        pump(&mut rt, "telegram initial", |s| {
            s.remote.telegram.status_loaded()
        })
        .await;

        // Open Advanced to toggle auto-mirror on, unpair chat, and remove bot config.
        click(&mut rt, "remote-telegram-advanced");
        click(&mut rt, "remote-telegram-automirror-switch");
        pump(&mut rt, "auto mirror toggled", |s| {
            s.remote.telegram.status_loaded()
        })
        .await;

        // Unpair chat with inline confirmation.
        click(&mut rt, "remote-telegram-unpair-99001");
        click(&mut rt, "remote-telegram-unpair-apply-99001");
        pump(&mut rt, "chat unpaired", |s| {
            s.remote.telegram.status_loaded()
        })
        .await;
        assert!(rt.find("remote-telegram-unpair-99001").is_none());

        // Remove bot config with inline confirmation.
        click(&mut rt, "remote-telegram-delete-open");
        click(&mut rt, "remote-telegram-delete-apply");
        pump(&mut rt, "bot removed", |s| {
            s.remote.telegram.status_loaded() && !s.remote.telegram.is_configured_or_enabled()
        })
        .await;
        assert!(rt.find("remote-telegram-enabled-switch").is_none());
    });
}

#[test]
fn telegram_forbidden_hides_card_on_remote_client() {
    platform::block_on(async {
        let server = MockServer::start(|method, path, _body| match (method, path) {
            ("GET", "/api/meta") => (
                200,
                "application/json",
                json!({"listeningMode":"all","localRequest":false}).to_string(),
            ),
            ("GET", "/api/remote-control/status") => (
                200,
                "application/json",
                json!({"manageable":false}).to_string(),
            ),
            ("GET", "/api/remote-control/devices") => {
                (200, "application/json", json!({"devices":[]}).to_string())
            }
            ("GET", "/api/telegram/status") => (
                403,
                "application/json",
                json!({"error":"host only"}).to_string(),
            ),
            _ => (404, "application/json", "{}".into()),
        })
        .await;

        let mut rt = chat_runtime(&server.base);
        pump(&mut rt, "telegram hidden on forbidden", |s| {
            s.remote.telegram.is_hidden()
        })
        .await;
        assert!(rt.find("remote-telegram-disclosure").is_none());
    });
}

#[test]
fn telegram_mutation_error_survives_trailing_refresh_and_clears_on_explicit_refresh() {
    platform::block_on(async {
        let server = MockServer::start(|method, path, _body| match (method, path) {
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
            ("GET", "/api/telegram/status") => (
                200,
                "application/json",
                configured_telegram_status(true, false, None, None, json!([])).to_string(),
            ),
            ("POST", "/api/telegram/pairing") => (
                502,
                "application/json",
                json!({"error":"telegram api unreachable"}).to_string(),
            ),
            _ => (404, "application/json", "{}".into()),
        })
        .await;

        let mut rt = chat_runtime(&server.base);
        pump(&mut rt, "telegram initial", |s| {
            s.remote.telegram.status_loaded()
        })
        .await;

        // Mutation failure triggers a trailing GET /api/telegram/status refresh;
        // the action error must survive that background reconciliation.
        click(&mut rt, "remote-telegram-pair-create");
        pump(&mut rt, "pairing error reconciled", |s| {
            s.remote.telegram.status_loaded() && s.remote.telegram.visible_error().is_some()
        })
        .await;
        assert_eq!(
            rt.state.remote.telegram.visible_error(),
            Some("remoteControl.telegram.error.verifyFailed")
        );

        // Explicit refresh clears the previous action error once status reloads.
        click(&mut rt, "remote-telegram-refresh");
        pump(&mut rt, "explicit refresh cleared error", |s| {
            s.remote.telegram.status_loaded() && s.remote.telegram.visible_error().is_none()
        })
        .await;
    });
}

#[test]
fn telegram_not_found_hides_card_without_flashing() {
    platform::block_on(async {
        let server = MockServer::start(|method, path, _body| match (method, path) {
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
            ("GET", "/api/telegram/status") => (
                404,
                "application/json",
                json!({"error":"Not found"}).to_string(),
            ),
            _ => (404, "application/json", "{}".into()),
        })
        .await;

        let mut rt = chat_runtime(&server.base);
        // Before the first status response arrives, the disclosure stays hidden.
        rt.frame(0.02);
        assert!(rt.find("remote-telegram-disclosure").is_none());

        pump(&mut rt, "telegram hidden on 404", |s| {
            s.remote.telegram.is_hidden()
        })
        .await;
        assert!(rt.find("remote-telegram-disclosure").is_none());
    });
}

#[test]
fn telegram_non_token_bad_request_reports_invalid_request_not_token() {
    platform::block_on(async {
        let server = MockServer::start(|method, path, _body| match (method, path) {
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
            ("GET", "/api/telegram/status") => (
                200,
                "application/json",
                configured_telegram_status(true, false, None, None, json!([])).to_string(),
            ),
            ("PUT", "/api/telegram/config") => (
                400,
                "application/json",
                json!({"error":"default chat is not paired"}).to_string(),
            ),
            _ => (404, "application/json", "{}".into()),
        })
        .await;

        let mut rt = chat_runtime(&server.base);
        pump(&mut rt, "telegram initial", |s| {
            s.remote.telegram.status_loaded()
        })
        .await;

        click(&mut rt, "remote-telegram-advanced");
        click(&mut rt, "remote-telegram-automirror-switch");
        pump(&mut rt, "non-token 400 error", |s| {
            s.remote.telegram.status_loaded() && s.remote.telegram.visible_error().is_some()
        })
        .await;
        assert_eq!(
            rt.state.remote.telegram.visible_error(),
            Some("remoteControl.telegram.error.invalidRequest")
        );
    });
}

#[test]
fn telegram_close_detaches_inflight_write_and_blocks_premature_refresh() {
    platform::block_on(async {
        let tg_state = Arc::new(Mutex::new(configured_telegram_status(
            true,
            false,
            None,
            None,
            json!([]),
        )));
        let state_ref = tg_state.clone();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let release_rx = Arc::new(tokio::sync::Mutex::new(Some(release_rx)));
        let release_ref = release_rx.clone();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let state_ref = state_ref.clone();
                let release_ref = release_ref.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let mut first = req.lines().next().unwrap_or("").split_whitespace();
                    let method = first.next().unwrap_or("");
                    let path = first.next().unwrap_or("");
                    let (status, body) = match (method, path) {
                        ("GET", "/api/meta") => (
                            200,
                            json!({"listeningMode":"local","localRequest":true}).to_string(),
                        ),
                        ("GET", "/api/remote-control/status") => {
                            (200, json!({"manageable":true}).to_string())
                        }
                        ("GET", "/api/remote-control/devices") => {
                            (200, json!({"devices":[]}).to_string())
                        }
                        ("GET", "/api/telegram/status") => {
                            (200, state_ref.lock().unwrap().clone().to_string())
                        }
                        ("PUT", "/api/telegram/config") => {
                            if let Some(rx) = release_ref.lock().await.take() {
                                let _ = rx.await;
                            }
                            let next =
                                configured_telegram_status(true, true, None, None, json!([]));
                            *state_ref.lock().unwrap() = next.clone();
                            (200, next.to_string())
                        }
                        _ => (404, "{}".into()),
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                });
            }
        });

        let mut rt = chat_runtime(&format!("http://127.0.0.1:{port}/"));
        pump(&mut rt, "telegram initial", |s| {
            s.remote.telegram.status_loaded()
        })
        .await;

        // Start a slow write, then close and reopen Settings before it returns.
        click(&mut rt, "remote-telegram-advanced");
        click(&mut rt, "remote-telegram-automirror-switch");
        assert!(rt.state.remote.telegram.has_write_in_flight());
        rt.update(|s, _| s.remote.close());
        rt.frame(0.02);
        // Reopening while the detached write is still running must keep it busy.
        rt.update(|s, _| poll_page(s));
        assert!(rt.state.remote.telegram.has_write_in_flight());
        assert!(!rt.state.remote.telegram.status_loaded());

        // Release the write: Remote Access alone must free the server picker, then Chat reads the
        // post-write status.
        let _ = release_tx.send(());
        rt.update(|s, _| s.chat = false);
        pump(&mut rt, "detached write drained on Remote Access", |s| {
            !s.remote.telegram.has_write_in_flight()
        })
        .await;
        rt.update(|s, _| s.chat = true);
        pump(&mut rt, "detached write settled and refreshed", |s| {
            s.remote.telegram.status_loaded()
        })
        .await;
        assert!(!rt.state.remote.telegram.has_write_in_flight());
    });
}

#[test]
fn telegram_links_single_direct_thread_with_private_topic_tests_and_unlinks() {
    platform::block_on(async {
        let tg_state = Arc::new(Mutex::new(configured_telegram_status(
            true,
            false,
            Some(99001),
            None,
            json!([{
                "chatId": 99001,
                "chatType": "private",
                "title": "Synthetic User",
                "username": "synth_user",
                "pairedByUserId": 99001,
                "pairedAt": 1700000000000u64
            }]),
        )));
        let state_ref = tg_state.clone();
        let bind_requests = Arc::new(Mutex::new(Vec::<Value>::new()));
        let bind_ref = bind_requests.clone();
        let test_requests = Arc::new(Mutex::new(Vec::<Value>::new()));
        let test_ref = test_requests.clone();

        let server = MockServer::start(move |method, path, body| {
            let value = match (method, path) {
                ("GET", "/api/meta") => json!({"listeningMode":"local","localRequest":true}),
                ("GET", "/api/remote-control/status") => json!({"manageable":true}),
                ("GET", "/api/remote-control/devices") => json!({"devices":[]}),
                ("GET", "/api/telegram/status") => state_ref.lock().unwrap().clone(),
                ("GET", "/api/direct/threads") => json!({
                    "threads": [{
                        "id": "dth_orion_1",
                        "target": { "sessionId": "ses_1", "directory": "/tmp/ws" },
                        "title": "Orion session",
                        "label": "Orion",
                        "unreadCount": 0,
                        "needsReply": false,
                        "createdAt": 1700000000000u64,
                        "updatedAt": 1700000000000u64,
                        "messageCount": 1
                    }]
                }),
                ("PUT", "/api/telegram/bindings/dth_orion_1") => {
                    let req: Value = serde_json::from_str(body).unwrap();
                    bind_ref.lock().unwrap().push(req);
                    let mut st = state_ref.lock().unwrap();
                    st["botTopicsEnabled"] = json!(true);
                    st["bindings"] = json!([{
                        "threadId": "dth_orion_1",
                        "chatId": 99001,
                        "messageThreadId": 101,
                        "topicName": "Orion",
                        "createdAt": 1700000001000u64
                    }]);
                    st.clone()
                }
                ("POST", "/api/telegram/test") => {
                    let req: Value = serde_json::from_str(body).unwrap();
                    test_ref.lock().unwrap().push(req);
                    json!({
                        "ok": true,
                        "chatId": 99001,
                        "messageThreadId": 101,
                        "messageId": 55
                    })
                }
                ("DELETE", "/api/telegram/bindings/dth_orion_1") => {
                    let mut st = state_ref.lock().unwrap();
                    st["bindings"] = json!([]);
                    st.clone()
                }
                _ => return (404, "application/json", "{}".into()),
            };
            (200, "application/json", value.to_string())
        })
        .await;

        let mut rt = chat_runtime(&server.base);
        pump(&mut rt, "telegram paired with threads", |s| {
            s.remote.telegram.status_loaded()
        })
        .await;

        // Step 3 shows the thread picker, dedicated topic switch (on by default), and Link button.
        assert!(rt.find("remote-telegram-thread-picker").is_some());
        assert!(rt.find("remote-telegram-create-topic-switch").is_some());
        click(&mut rt, "remote-telegram-thread-link");
        pump(&mut rt, "thread bound to private topic", |s| {
            s.remote.telegram.status_loaded()
        })
        .await;

        let binds = bind_requests.lock().unwrap().clone();
        assert_eq!(binds.len(), 1);
        assert_eq!(binds[0]["chatId"], 99001);
        assert_eq!(binds[0]["createTopic"], true);

        // Bound thread offers Open topic, Send test, and Unlink.
        assert!(rt.find("remote-telegram-open-topic-dth_orion_1").is_some());
        click(&mut rt, "remote-telegram-test-dth_orion_1");
        pump(&mut rt, "test message sent", |s| {
            s.remote.telegram.status_loaded()
                && s.remote.telegram.test_sent_target() == Some(Some("dth_orion_1"))
        })
        .await;
        let tests = test_requests.lock().unwrap().clone();
        assert_eq!(tests.len(), 1);
        assert_eq!(tests[0]["threadId"], "dth_orion_1");

        // Unlink clears the binding and restores the thread picker.
        click(&mut rt, "remote-telegram-unlink-dth_orion_1");
        pump(&mut rt, "thread unlinked", |s| {
            s.remote.telegram.status_loaded()
        })
        .await;
        assert!(rt.find("remote-telegram-open-topic-dth_orion_1").is_none());
        assert!(rt.find("remote-telegram-thread-picker").is_some());
    });
}

#[test]
fn telegram_threads_failure_test_error_and_duplicate_labels_remain_resilient() {
    platform::block_on(async {
        let tg_state = Arc::new(Mutex::new(json!({
            "configured": true,
            "enabled": true,
            "running": true,
            "botId": 123456,
            "botUsername": "synthetic_direct_bot",
            "maskedToken": "123456:***",
            "autoMirrorNewThreads": true,
            "defaultChatId": null,
            "activePairing": null,
            "pairedChats": [{
                "chatId": 99001,
                "chatType": "private",
                "title": "Synthetic User",
                "pairedByUserId": 99001,
                "pairedAt": 1700000000000u64
            }],
            "bindings": [{
                "threadId": "dth_bound_1",
                "chatId": 99001,
                "messageThreadId": 101,
                "topicName": "Bound",
                "createdAt": 1700000001000u64
            }]
        })));
        let state_ref = tg_state.clone();
        let fail_threads = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let fail_threads_ref = fail_threads.clone();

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
            ("GET", "/api/telegram/status") => (
                200,
                "application/json",
                state_ref.lock().unwrap().clone().to_string(),
            ),
            ("GET", "/api/direct/threads") => {
                if fail_threads_ref.load(std::sync::atomic::Ordering::SeqCst) {
                    (500, "application/json", json!({"error":"boom"}).to_string())
                } else {
                    (
                        200,
                        "application/json",
                        json!({
                            "threads": [
                                {
                                    "id": "dth_dup_a",
                                    "target": { "sessionId": "ses_a", "directory": "/tmp/a" },
                                    "title": "Shared Title",
                                    "unreadCount": 0,
                                    "needsReply": false,
                                    "createdAt": 1700000000000u64,
                                    "updatedAt": 1700000000000u64,
                                    "messageCount": 1
                                },
                                {
                                    "id": "dth_dup_b",
                                    "target": { "sessionId": "ses_b", "directory": "/tmp/b" },
                                    "title": "Shared Title",
                                    "unreadCount": 0,
                                    "needsReply": false,
                                    "createdAt": 1700000000000u64,
                                    "updatedAt": 1700000000000u64,
                                    "messageCount": 1
                                }
                            ]
                        })
                        .to_string(),
                    )
                }
            }
            ("POST", "/api/telegram/test") => (
                502,
                "application/json",
                json!({"error":"telegram unavailable"}).to_string(),
            ),
            _ => (404, "application/json", "{}".into()),
        })
        .await;

        let mut rt = chat_runtime(&server.base);
        pump(
            &mut rt,
            "status loads even when direct threads fails",
            |s| s.remote.telegram.status_loaded(),
        )
        .await;
        assert!(rt.find("remote-telegram-test-dth_bound_1").is_some());
        assert!(rt.find("remote-telegram-auto-mirror-ready").is_none());

        // Test send failure clears test_sent_for and surfaces an inline error.
        click(&mut rt, "remote-telegram-test-dth_bound_1");
        pump(&mut rt, "test failure surfaced", |s| {
            s.remote.telegram.status_loaded() && s.remote.telegram.visible_error().is_some()
        })
        .await;
        assert_eq!(rt.state.remote.telegram.test_sent_target(), None);

        // Once Direct threads load with duplicate display names, the picker renders cleanly.
        fail_threads.store(false, std::sync::atomic::Ordering::SeqCst);
        click(&mut rt, "remote-telegram-refresh");
        pump(&mut rt, "duplicate threads loaded", |s| {
            s.remote.telegram.status_loaded()
        })
        .await;
        assert!(rt.find("remote-telegram-thread-picker").is_some());

        // Auto-mirror without default_chat_id must not render Ready or Send test.
        {
            let mut st = tg_state.lock().unwrap();
            st["bindings"] = json!([]);
        }
        click(&mut rt, "remote-telegram-refresh");
        pump(&mut rt, "unbound auto-mirror without default chat", |s| {
            s.remote.telegram.status_loaded()
        })
        .await;
        assert!(rt.find("remote-telegram-auto-mirror-ready").is_none());
    });
}

#[test]
fn a_rechecked_server_keeps_its_cards_and_an_unreachable_one_shows_the_error() {
    platform::block_on(async {
        const TOKEN: &str = "123456:SYNTHETIC_TEST_TOKEN";
        let server = MockServer::start(|method, path, _| match (method, path) {
            ("GET", "/api/meta") => (
                200,
                "application/json",
                json!({"listeningMode":"local","localRequest":true}).to_string(),
            ),
            ("GET", "/api/telegram/status") => {
                (200, "application/json", empty_telegram_status().to_string())
            }
            _ => (404, "application/json", "{}".into()),
        })
        .await;
        let error = crate::strings::with_locale("en", || crate::strings::t("rune.connect_error"));
        let mut rt = chat_runtime(&server.base);
        pump(&mut rt, "bridges read", |s| {
            s.remote.telegram.status_loaded()
                && s.remote.discord.is_hidden()
                && s.remote.slack.is_hidden()
        })
        .await;
        click(&mut rt, "remote-telegram-disclosure");
        rt.update(|s, _| s.remote.telegram.set_token_for_test(TOKEN));
        rt.frame(0.02);

        // The event stream drops: the card and what was typed stay, and nothing is sent.
        rt.update(|s, _| s.shared.borrow_mut().mark_transport_lost());
        pump(&mut rt, "server being rechecked", |_| true).await;
        click(&mut rt, "remote-telegram-token-save");
        assert_eq!(rt.state.remote.telegram.token_text(), TOKEN);
        assert!(rt.find("remote-telegram-token-input").is_some());
        assert!(!find_text(&rt.accessibility_json(), error));

        rt.update(|s, _| s.shared.borrow_mut().clear_transport_lost_for_test());
        pump(&mut rt, "read again once verified", |s| {
            s.remote.telegram.status_loaded()
        })
        .await;
        assert_eq!(rt.state.remote.telegram.token_text(), TOKEN);
        let log = server.log.lock().unwrap().clone();
        assert!(!log.iter().any(|(method, _, _)| method != "GET"));

        rt.update(|s, _| {
            let mut prefs = s.shared.borrow_mut();
            prefs.mark_transport_lost();
            prefs.fixture_config_read_failed(true);
        });
        pump(&mut rt, "server unreachable", |_| true).await;
        assert!(rt.find("remote-telegram-disclosure").is_none());
        assert!(find_text(&rt.accessibility_json(), error));
    });
}
