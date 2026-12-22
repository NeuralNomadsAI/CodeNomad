//! Synthetic integration tests for Telegram Bot API 10.5 private-chat topics (`setMySettings`,
//! `createForumTopic`, `message_thread_id`), explicit-reply vs topic isolation, `POST /api/telegram/test`,
//! `autoMirrorNewThreads` opt-in default, and cross-bridge echo/fan-out suppression.
use std::time::Duration;

use axum::http::{Method, StatusCode as Status};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{
    model, run,
    tests::{VALID_TOKEN, call_tg_route, setup},
};
use crate::{
    auth::Principal,
    direct::{self, model::SourceRef, store::ReplyInput},
};

#[tokio::test]
async fn private_topics_isolate_agents_preserve_root_and_reject_cross_topic_replies() {
    let h = setup("tg-private-topics").await;
    let principal = Principal(CancellationToken::new());
    let stop = CancellationToken::new();
    let worker = tokio::spawn(run(h.app.clone(), stop.clone()));

    // 1. Fresh config defaults autoMirrorNewThreads to false (opt-in global broadcast).
    let (st, _, cfg) = call_tg_route(
        &h.app,
        Method::PUT,
        "/api/telegram/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_TOKEN, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::OK);
    assert_eq!(cfg["autoMirrorNewThreads"], false);
    assert_eq!(cfg["botTopicsEnabled"], false);

    // 2. Pair private chat 9001 via /start <CODE>.
    let (st, _, pair_body) =
        call_tg_route(&h.app, Method::POST, "/api/telegram/pairing", principal.clone(), false, None).await;
    assert_eq!(st, Status::OK);
    let code = pair_body["code"].as_str().unwrap().to_owned();
    h.tg.push_update(json!({
        "update_id": 1,
        "message": {
            "message_id": 10,
            "from": { "id": 9001, "is_bot": false, "username": "alice" },
            "chat": { "id": 9001, "type": "private", "username": "alice" },
            "text": format!("/start {code}")
        }
    }));
    let _ = h.tg.wait_sent_count(1).await;

    // 3. Publish three Direct threads on one host: Root, Agent A (Orion), Agent B (Mobile).
    let root_pub = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_tg_root",
        Some(json!({ "title": "Main", "label": "Main", "kind": "info", "text": "Root ready" })),
    )
    .await
    .unwrap()
    .0;
    let root_tid = root_pub["result"]["thread"]["id"].as_str().unwrap().to_owned();

    let a_pub = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_tg_orion",
        Some(json!({ "title": "Release", "label": "Orion", "kind": "info", "text": "Orion booted" })),
    )
    .await
    .unwrap()
    .0;
    let a_tid = a_pub["result"]["thread"]["id"].as_str().unwrap().to_owned();

    let b_pub = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_tg_mobile",
        Some(json!({ "title": "Android", "label": "Mobile", "kind": "info", "text": "Mobile booted" })),
    )
    .await
    .unwrap()
    .0;
    let b_tid = b_pub["result"]["thread"]["id"].as_str().unwrap().to_owned();

    // Because autoMirrorNewThreads=false, none of the unbound threads mirrored yet (only pairing ack sent).
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert_eq!(h.tg.wait_sent_count(1).await.len(), 1);

    // 4. Bind Root to the main private chat (no topic), then create dedicated private topics for A and B.
    let (st, _, _) = call_tg_route(
        &h.app,
        Method::PUT,
        &format!("/api/telegram/bindings/{root_tid}"),
        principal.clone(),
        false,
        Some(json!({ "chatId": 9001 })),
    )
    .await;
    assert_eq!(st, Status::OK);

    // Reject conflicting createTopic + messageThreadId.
    let (st, _, _) = call_tg_route(
        &h.app,
        Method::PUT,
        &format!("/api/telegram/bindings/{a_tid}"),
        principal.clone(),
        false,
        Some(json!({ "chatId": 9001, "createTopic": true, "messageThreadId": 77 })),
    )
    .await;
    assert_eq!(st, Status::BAD_REQUEST);

    let (st, _, bind_a) = call_tg_route(
        &h.app,
        Method::PUT,
        &format!("/api/telegram/bindings/{a_tid}"),
        principal.clone(),
        false,
        Some(json!({ "chatId": 9001, "createTopic": true })),
    )
    .await;
    assert_eq!(st, Status::OK);
    assert_eq!(bind_a["botTopicsEnabled"], true);
    let topic_a = bind_a["bindings"].as_array().unwrap().iter().find(|b| b["threadId"] == a_tid).unwrap();
    let mtid_a = topic_a["messageThreadId"].as_i64().unwrap();
    assert_eq!(topic_a["topicName"], "Orion");

    let (st, _, bind_b) = call_tg_route(
        &h.app,
        Method::PUT,
        &format!("/api/telegram/bindings/{b_tid}"),
        principal.clone(),
        false,
        Some(json!({ "chatId": 9001, "createTopic": true, "topicName": "Mobile & Server" })),
    )
    .await;
    assert_eq!(st, Status::OK);
    let topic_b = bind_b["bindings"].as_array().unwrap().iter().find(|b| b["threadId"] == b_tid).unwrap();
    let mtid_b = topic_b["messageThreadId"].as_i64().unwrap();
    assert_ne!(mtid_a, mtid_b);
    assert_eq!(topic_b["topicName"], "Mobile & Server");

    // setMySettings must be called once with both has_topics_enabled and has_topic_sidebar.
    let settings_calls = h.tg.settings_calls.lock().unwrap().clone();
    assert_eq!(settings_calls.len(), 1);
    assert_eq!(settings_calls[0]["has_topics_enabled"], true);
    assert_eq!(settings_calls[0]["has_topic_sidebar"], true);
    // Existing pairing and root binding remain intact.
    assert_eq!(bind_b["pairedChats"].as_array().unwrap().len(), 1);
    assert_eq!(bind_b["bindings"].as_array().unwrap().len(), 3);

    // 5. POST /api/telegram/test targets strictly topic A (never leaks to root), rejects unbound/remote.
    let (st, cc, test_ok) = call_tg_route(
        &h.app,
        Method::POST,
        "/api/telegram/test",
        principal.clone(),
        false,
        Some(json!({ "threadId": a_tid })),
    )
    .await;
    assert_eq!(st, Status::OK);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert_eq!(test_ok["ok"], true);
    assert_eq!(test_ok["chatId"], 9001);
    assert_eq!(test_ok["messageThreadId"], mtid_a);

    let (st, _, _) =
        call_tg_route(&h.app, Method::POST, "/api/telegram/test", principal.clone(), true, Some(json!({}))).await;
    assert_eq!(st, Status::NOT_FOUND);

    // Unbound threadId must fail closed (404, never fall back to root); mismatched chatId fails with 400.
    let (st, _, _) = call_tg_route(
        &h.app,
        Method::POST,
        "/api/telegram/test",
        principal.clone(),
        false,
        Some(json!({ "threadId": "dth_unbound_123" })),
    )
    .await;
    assert_eq!(st, Status::NOT_FOUND);

    let (st, _, _) = call_tg_route(
        &h.app,
        Method::POST,
        "/api/telegram/test",
        principal.clone(),
        false,
        Some(json!({ "threadId": a_tid, "chatId": 9999 })),
    )
    .await;
    assert_eq!(st, Status::BAD_REQUEST);

    // 6. Publish agent messages into Root, Topic A (with sourceRef), and Topic B.
    let src_a = SourceRef { kind: "mission-run".into(), id: "run_a".into(), version: Some("v3".into()) };
    let _ = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_tg_root",
        Some(json!({ "threadId": root_tid, "kind": "question", "text": "Root ping?" })),
    )
    .await
    .unwrap();
    let _ = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_tg_orion",
        Some(json!({
            "threadId": a_tid,
            "kind": "question",
            "text": "Orion ping?",
            "sourceRef": src_a,
        })),
    )
    .await
    .unwrap();
    let _ = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_tg_mobile",
        Some(json!({ "threadId": b_tid, "kind": "question", "text": "Mobile ping?" })),
    )
    .await
    .unwrap();

    // Expect: 1 pairing ack + 1 test msg + 3 mirrored messages = 5 total.
    let sent = h.tg.wait_sent_count(5).await;
    let sent_root = sent.iter().find(|m| m.text.contains("Root ping?")).unwrap();
    let sent_a = sent.iter().find(|m| m.text.contains("Orion ping?")).unwrap();
    let sent_b = sent.iter().find(|m| m.text.contains("Mobile ping?")).unwrap();
    assert_eq!(sent_root.message_thread_id, None);
    assert_eq!(sent_a.message_thread_id, Some(mtid_a));
    assert_eq!(sent_b.message_thread_id, Some(mtid_b));

    // 7. Cross-topic reply (inside Topic A, replying to Topic B's message ID) must fail closed!
    h.tg.push_update(json!({
        "update_id": 2,
        "message": {
            "message_id": 20,
            "message_thread_id": mtid_a,
            "from": { "id": 9001, "is_bot": false },
            "chat": { "id": 9001, "type": "private" },
            "reply_to_message": { "message_id": sent_b.message_id },
            "text": "Cross-topic leak attempt"
        }
    }));
    // Wait for ambiguity notice sent inside Topic A (sent count -> 6) and confirm 0 prompts delivered.
    let sent_after_cross = h.tg.wait_sent_count(6).await;
    assert_eq!(sent_after_cross.last().unwrap().message_thread_id, Some(mtid_a));
    assert!(h.oc.prompts.lock().unwrap().is_empty(), "cross-topic reply must never deliver a prompt");

    // 8. Plain message in Topic A (with Telegram's topic-root reply marker), plain in Topic B,
    //    explicit reply in Topic A, and plain in Root all route strictly to their own sessions.
    h.tg.push_update(json!({
        "update_id": 3,
        "message": {
            "message_id": 21,
            "message_thread_id": mtid_a,
            "reply_to_message": { "message_id": mtid_a },
            "from": { "id": 9001, "is_bot": false },
            "chat": { "id": 9001, "type": "private" },
            "text": "Plain for Orion"
        }
    }));
    h.tg.push_update(json!({
        "update_id": 4,
        "message": {
            "message_id": 22,
            "message_thread_id": mtid_b,
            "from": { "id": 9001, "is_bot": false },
            "chat": { "id": 9001, "type": "private" },
            "text": "Plain for Mobile"
        }
    }));
    h.tg.push_update(json!({
        "update_id": 5,
        "message": {
            "message_id": 23,
            "from": { "id": 9001, "is_bot": false },
            "chat": { "id": 9001, "type": "private" },
            "text": "Plain for Root"
        }
    }));
    h.tg.push_update(json!({
        "update_id": 6,
        "message": {
            "message_id": 24,
            "message_thread_id": mtid_a,
            "reply_to_message": { "message_id": sent_a.message_id },
            "from": { "id": 9001, "is_bot": false },
            "chat": { "id": 9001, "type": "private" },
            "text": "Explicit reply for Orion"
        }
    }));

    let prompts = h.oc.wait_prompt_count(4).await;
    assert_eq!(prompts[0].session_id, "ses_tg_orion");
    assert_eq!(prompts[1].session_id, "ses_tg_mobile");
    assert_eq!(prompts[2].session_id, "ses_tg_root");
    assert_eq!(prompts[3].session_id, "ses_tg_orion");
    let thread_a = h.app.direct.get_thread(&a_tid).unwrap();
    let explicit = thread_a.messages.iter().find(|m| m.text == "Explicit reply for Orion").unwrap();
    assert_eq!(explicit.source_ref.as_ref(), Some(&src_a));

    // 9. Cross-bridge echo/fan-out suppression: a Direct reply coming from discord: or slack:
    //    must NEVER be mirrored outbound to Telegram.
    let count_before_foreign = h.tg.wait_sent_count(6).await.len();
    let _ = direct::submit_user_reply(
        &h.app,
        &principal,
        ReplyInput {
            thread_id: a_tid.clone(),
            text: "From Discord bridge".into(),
            in_reply_to: None,
            choice_id: None,
            source_ref: None,
            client_message_id: "discord-msg-1".into(),
            device_id: Some("discord:424242".into()),
        },
    )
    .await
    .unwrap();
    let _ = direct::submit_user_reply(
        &h.app,
        &principal,
        ReplyInput {
            thread_id: b_tid.clone(),
            text: "From Slack bridge".into(),
            in_reply_to: None,
            choice_id: None,
            source_ref: None,
            client_message_id: "slack-msg-1".into(),
            device_id: Some("slack:U9999".into()),
        },
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    let count_after_foreign = h.tg.wait_sent_count(count_before_foreign).await.len();
    assert_eq!(
        count_before_foreign, count_after_foreign,
        "replies originating from Discord or Slack must never fan out to Telegram"
    );

    stop.cancel();
    assert!(tokio::time::timeout(Duration::from_secs(5), worker).await.unwrap().unwrap());
    assert!(!h.app.telegram.status(model::now_ms()).unwrap().running);
}

#[tokio::test]
async fn truncate_utf16_handles_tiny_budgets_and_topic_writes_fence_stale_config_epoch() {
    use crate::direct::bridge_common::truncate_utf16;

    assert_eq!(truncate_utf16("hello", 0), "");
    assert_eq!(truncate_utf16("😀", 0), "");
    assert_eq!(truncate_utf16("hello", 1), "…");
    assert_eq!(truncate_utf16("😀", 1), "…");
    assert_eq!(truncate_utf16("a", 1), "a");
    assert_eq!(truncate_utf16("a😀b", 3), "a…");

    let h = setup("stale-epoch-fencing").await;
    let principal = Principal(CancellationToken::new());
    let (st, _, _) = call_tg_route(
        &h.app,
        Method::PUT,
        "/api/telegram/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_TOKEN, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::OK);

    let (st, _, challenge) =
        call_tg_route(&h.app, Method::POST, "/api/telegram/pairing", principal.clone(), false, None).await;
    assert_eq!(st, Status::OK);
    let code = challenge["code"].as_str().unwrap().to_owned();
    let normalized = model::parse_pairing_command(&format!("/pair {code}"), None).unwrap();
    let paired = h
        .app
        .telegram
        .try_complete_pairing_at_epoch(
            None,
            &normalized,
            model::PairedChat {
                chat_id: 9001,
                chat_type: "private".into(),
                title: Some("Alice".into()),
                username: Some("alice".into()),
                paired_by_user_id: 9001,
                paired_at: model::now_ms(),
            },
            model::now_ms(),
        )
        .unwrap();
    assert!(matches!(paired, super::store::PairingOutcome::Paired(_)));

    let (stale_epoch, _, is_private, topics_enabled) = h.app.telegram.topic_creation_context(9001).unwrap();
    assert!(is_private);
    assert!(!topics_enabled);

    // Deleting the config bumps config_epoch; subsequent fenced writes from an earlier epoch fail closed.
    let (st, _, _) = call_tg_route(&h.app, Method::DELETE, "/api/telegram/config", principal, false, None).await;
    assert_eq!(st, Status::NO_CONTENT);

    assert!(h.app.telegram.mark_bot_topics_enabled(stale_epoch, true).is_err());
    assert!(
        h.app
            .telegram
            .set_binding("dth_stale".into(), 9001, Some(101), Some("Stale".into()), Some(stale_epoch), model::now_ms())
            .is_err()
    );
    let after = h.app.telegram.status(model::now_ms()).unwrap();
    assert!(!after.configured);
    assert!(!after.bot_topics_enabled);
    assert!(after.bindings.is_empty());
}
