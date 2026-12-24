use super::*;
use serde_json::json;

#[test]
fn telegram_test_sent_clears_when_sse_changes_bound_topic_or_default_chat() {
    platform::block_on(async {
        let tg_state = Arc::new(Mutex::new(json!({
            "configured": true,
            "enabled": true,
            "running": true,
            "botId": 123456,
            "botUsername": "synthetic_direct_bot",
            "maskedToken": "123456:***",
            "autoMirrorNewThreads": true,
            "defaultChatId": 99001,
            "activePairing": null,
            "pairedChats": [
                {
                    "chatId": 99001,
                    "chatType": "private",
                    "title": "Chat A",
                    "pairedByUserId": 99001,
                    "pairedAt": 1700000000000u64
                },
                {
                    "chatId": 99002,
                    "chatType": "private",
                    "title": "Chat B",
                    "pairedByUserId": 99002,
                    "pairedAt": 1700000000001u64
                }
            ],
            "bindings": [{
                "threadId": "dth_orion_1",
                "chatId": 99001,
                "messageThreadId": 101,
                "topicName": "Topic A",
                "createdAt": 1700000001000u64
            }]
        })));
        let state_ref = tg_state.clone();
        let status_reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let status_reads_ref = status_reads.clone();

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
            ("GET", "/api/telegram/status") => {
                status_reads_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                (
                    200,
                    "application/json",
                    state_ref.lock().unwrap().clone().to_string(),
                )
            }
            ("GET", "/api/direct/threads") => {
                (200, "application/json", json!({"threads": []}).to_string())
            }
            ("POST", "/api/telegram/test") => {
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
                            "chatId": binding["chatId"],
                            "messageThreadId": binding["messageThreadId"],
                            "messageId": 701
                        })
                        .to_string(),
                    )
                } else {
                    (
                        200,
                        "application/json",
                        json!({
                            "ok": true,
                            "chatId": st["defaultChatId"],
                            "messageThreadId": null,
                            "messageId": 702
                        })
                        .to_string(),
                    )
                }
            }
            _ => (404, "application/json", "{}".into()),
        })
        .await;

        let mut rt = chat_runtime(&server.base);
        pump(&mut rt, "initial bound topic A", |s| {
            s.remote.telegram.status_loaded()
        })
        .await;

        // 1. Send test to thread T bound to topic A (chat 99001, topic 101).
        click(&mut rt, "remote-telegram-test-dth_orion_1");
        pump(&mut rt, "test sent to topic A", |s| {
            s.remote.telegram.status_loaded() && s.remote.telegram.test_sent_destination().is_some()
        })
        .await;
        let tested = rt.state.remote.telegram.test_sent_destination().unwrap();
        assert_eq!(tested.thread_id.as_deref(), Some("dth_orion_1"));
        assert_eq!(tested.chat_id, 99001);
        assert_eq!(tested.message_thread_id, Some(101));

        // Another window rebinds thread T to topic B (topic 202) and notifies via SSE.
        {
            let mut st = tg_state.lock().unwrap();
            st["bindings"] = json!([{
                "threadId": "dth_orion_1",
                "chatId": 99001,
                "messageThreadId": 202,
                "topicName": "Topic B",
                "createdAt": 1700000002000u64
            }]);
        }
        let reads_before = status_reads.load(std::sync::atomic::Ordering::SeqCst);
        rt.update(|s, _| {
            s.shared.borrow().invalidate_telegram();
        });
        pump(
            &mut rt,
            "sse rebind to topic B clears stale test badge",
            |s| {
                status_reads.load(std::sync::atomic::Ordering::SeqCst) > reads_before
                    && s.remote.telegram.status_loaded()
            },
        )
        .await;
        assert_eq!(rt.state.remote.telegram.test_sent_destination(), None);

        // 2. Switch to auto-mirror mode with defaultChatId = 99001 and send default test.
        {
            let mut st = tg_state.lock().unwrap();
            st["bindings"] = json!([]);
            st["defaultChatId"] = json!(99001);
        }
        let reads_before = status_reads.load(std::sync::atomic::Ordering::SeqCst);
        rt.update(|s, _| {
            s.shared.borrow().invalidate_telegram();
        });
        pump(&mut rt, "auto-mirror mode on chat 99001", |s| {
            status_reads.load(std::sync::atomic::Ordering::SeqCst) > reads_before
                && s.remote.telegram.status_loaded()
        })
        .await;
        assert!(rt.find("remote-telegram-test-default").is_some());
        click(&mut rt, "remote-telegram-test-default");
        pump(&mut rt, "default test sent to chat 99001", |s| {
            s.remote.telegram.status_loaded() && s.remote.telegram.test_sent_destination().is_some()
        })
        .await;
        let tested = rt.state.remote.telegram.test_sent_destination().unwrap();
        assert_eq!(tested.thread_id, None);
        assert_eq!(tested.chat_id, 99001);
        assert_eq!(tested.message_thread_id, None);

        // Another window switches defaultChatId to 99002 and notifies via SSE.
        {
            let mut st = tg_state.lock().unwrap();
            st["defaultChatId"] = json!(99002);
        }
        let reads_before = status_reads.load(std::sync::atomic::Ordering::SeqCst);
        rt.update(|s, _| {
            s.shared.borrow().invalidate_telegram();
        });
        pump(
            &mut rt,
            "sse default chat change clears stale test badge",
            |s| {
                status_reads.load(std::sync::atomic::Ordering::SeqCst) > reads_before
                    && s.remote.telegram.status_loaded()
            },
        )
        .await;
        assert_eq!(rt.state.remote.telegram.test_sent_destination(), None);
    });
}
