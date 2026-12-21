use std::{sync::atomic::Ordering, time::Duration};

use axum::http::{Method, StatusCode as Status};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{
    model, run, store,
    tests::{VALID_TOKEN, call_tg_route, setup},
};
use crate::{
    auth::Principal,
    direct::{self, model::DeliveryStatus, store::ReplyInput},
};

#[tokio::test]
async fn bidirectional_mirror_choices_swipe_reply_idempotency_and_echo_suppression() {
    let h = setup("tg-bidi").await;
    let principal = Principal(CancellationToken::new());
    let stop = CancellationToken::new();
    let worker = tokio::spawn(run(h.app.clone(), stop.clone()));

    let (st, _, _) = call_tg_route(
        &h.app,
        Method::PUT,
        "/api/telegram/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_TOKEN, "enabled": true, "autoMirrorNewThreads": true })),
    )
    .await;
    assert_eq!(st, Status::OK);

    // Pair DM chat 4242 directly via store pairing challenge.
    let (challenge, _) = h.app.telegram.issue_pairing_code(model::now_ms()).unwrap();
    let normalized = model::normalize_pairing_code(&challenge.code).unwrap();
    assert!(matches!(
        h.app
            .telegram
            .try_complete_pairing(
                &normalized,
                model::PairedChat {
                    chat_id: 4242,
                    chat_type: "private".into(),
                    title: None,
                    username: Some("pascal".into()),
                    paired_by_user_id: 4242,
                    paired_at: model::now_ms(),
                },
                model::now_ms(),
            )
            .unwrap(),
        store::PairingOutcome::Paired(_)
    ));

    // 1. Agent publishes Q1 with choices + sourceRef -> mirrored outbound with inline buttons.
    let q1 = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_tg_a",
        Some(json!({
            "title": "Orion",
            "kind": "question",
            "text": "Approve deployment?",
            "choices": [
                { "id": "approve", "label": "Approve" },
                { "id": "hold", "label": "Hold" }
            ],
            "sourceRef": { "kind": "visa", "id": "V-42", "version": "v3" },
        })),
    )
    .await
    .unwrap()
    .0;
    let tid = q1["result"]["thread"]["id"].as_str().unwrap().to_owned();
    let q1_id = q1["result"]["message"]["id"].as_str().unwrap().to_owned();

    let sent = h.tg.wait_sent_count(1).await;
    assert_eq!(sent[0].chat_id, 4242);
    assert!(sent[0].text.contains("[Orion · Question]"));
    assert!(sent[0].text.contains("Approve deployment?"));
    assert_eq!(sent[0].inline_keyboard.len(), 2);
    let approve_cb_data = sent[0].inline_keyboard[0][0].1.clone();
    assert!(approve_cb_data.len() <= 64);

    // 2. User taps Approve -> delivers once to OpenCode with inReplyTo, choiceId, sourceRef.
    h.tg.push_update(json!({
        "update_id": 10,
        "callback_query": {
            "id": "cb_1",
            "from": { "id": 4242, "is_bot": false },
            "message": { "message_id": sent[0].message_id, "chat": { "id": 4242, "type": "private" } },
            "data": approve_cb_data
        }
    }));
    let prompts = h.oc.wait_prompt_count(1).await;
    assert_eq!(prompts[0].session_id, "ses_tg_a");
    let prompt_text = prompts[0].body["text"].as_str().unwrap();
    assert!(prompt_text.contains("Approve"));
    assert!(prompt_text.contains("visa:V-42@v3"));

    let answers = h.tg.wait_callback_count(1).await;
    assert_eq!(answers[0].callback_query_id, "cb_1");
    assert_eq!(answers[0].text.as_deref(), Some("Sent"));
    let cleared = h.tg.wait_clear_count(1).await;
    assert_eq!(cleared[0], (4242, sent[0].message_id));

    let thread_after_q1 = h.app.direct.get_thread(&tid).unwrap();
    let user_reply = thread_after_q1.messages.last().unwrap();
    assert_eq!(user_reply.in_reply_to.as_deref(), Some(q1_id.as_str()));
    assert_eq!(user_reply.choice_id.as_deref(), Some("approve"));
    assert_eq!(user_reply.source_ref.as_ref().map(|s| s.id.as_str()), Some("V-42"));
    assert_eq!(user_reply.delivery.as_ref().map(|d| d.status), Some(DeliveryStatus::Delivered));

    // Double-tap of the same button with a new callback_query.id must deduplicate (still 1 prompt).
    h.tg.push_update(json!({
        "update_id": 11,
        "callback_query": {
            "id": "cb_2",
            "from": { "id": 4242, "is_bot": false },
            "message": { "message_id": sent[0].message_id, "chat": { "id": 4242, "type": "private" } },
            "data": approve_cb_data
        }
    }));
    h.tg.wait_callback_count(2).await;
    assert_eq!(h.oc.prompts.lock().unwrap().len(), 1, "double-tapped choice must not double-deliver");

    // 3. Agent publishes Q2 -> mirrored as Telegram message M2 -> user swipe-replies to M2.
    let q2 = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_tg_a",
        Some(json!({
            "threadId": tid,
            "kind": "question",
            "text": "Any release note?",
            "sourceRef": { "kind": "visa", "id": "V-43", "version": "v1" },
        })),
    )
    .await
    .unwrap()
    .0;
    let q2_id = q2["result"]["message"]["id"].as_str().unwrap().to_owned();
    // Telegram reply from step 2 must NOT have echoed back, so M2 is sent[1].
    let sent = h.tg.wait_sent_count(2).await;
    assert!(sent[1].text.contains("Any release note?"));
    // Wait until outbound worker finishes persisting the mirrored message lookup entry.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !h.app.telegram.is_direct_message_mirrored(&tid, &q2_id) {
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting for mirrored entry persistence");
        tokio::task::yield_now().await;
    }

    h.tg.push_update(json!({
        "update_id": 12,
        "message": {
            "message_id": 501,
            "from": { "id": 4242, "is_bot": false },
            "chat": { "id": 4242, "type": "private" },
            "reply_to_message": { "message_id": sent[1].message_id },
            "text": "Ship it"
        }
    }));
    let prompts = h.oc.wait_prompt_count(2).await;
    assert!(prompts[1].body["text"].as_str().unwrap().contains("Ship it"));
    assert!(prompts[1].body["text"].as_str().unwrap().contains("visa:V-43@v1"));

    // Replay same (chat_id, message_id) update -> idempotent, still 2 prompts.
    let polls_now = h.tg.poll_count.load(Ordering::SeqCst);
    h.tg.push_update(json!({
        "update_id": 13,
        "message": {
            "message_id": 501,
            "from": { "id": 4242, "is_bot": false },
            "chat": { "id": 4242, "type": "private" },
            "reply_to_message": { "message_id": sent[1].message_id },
            "text": "Ship it"
        }
    }));
    h.tg.wait_polls_after(polls_now + 2).await;
    assert_eq!(h.oc.prompts.lock().unwrap().len(), 2);
    let thread_after_q2 = h.app.direct.get_thread(&tid).unwrap();
    assert_eq!(thread_after_q2.messages.last().unwrap().in_reply_to.as_deref(), Some(q2_id.as_str()));

    // 4. Desktop/Mobile human reply (device_id = None) mirrors outbound to Telegram.
    let desktop_out = direct::submit_user_reply(
        &h.app,
        &principal,
        ReplyInput {
            thread_id: tid.clone(),
            text: "Following up from Desktop".into(),
            in_reply_to: None,
            choice_id: None,
            source_ref: None,
            client_message_id: "desktop-cid-1".into(),
            device_id: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(desktop_out.message.delivery.as_ref().map(|d| d.status), Some(DeliveryStatus::Delivered));
    let sent = h.tg.wait_sent_count(3).await;
    assert!(sent[2].text.contains("[Orion · You]"));
    assert!(sent[2].text.contains("Following up from Desktop"));

    stop.cancel();
    assert!(worker.await.unwrap());
}

#[tokio::test]
async fn ambiguity_fails_closed_topic_binding_isolates_and_unpair_revokes_in_flight() {
    let h = setup("tg-routing-revoke").await;
    let principal = Principal(CancellationToken::new());
    let stop = CancellationToken::new();
    let worker = tokio::spawn(run(h.app.clone(), stop.clone()));

    let (st, _, _) = call_tg_route(
        &h.app,
        Method::PUT,
        "/api/telegram/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_TOKEN, "enabled": true, "autoMirrorNewThreads": true })),
    )
    .await;
    assert_eq!(st, Status::OK);

    let (challenge, _) = h.app.telegram.issue_pairing_code(model::now_ms()).unwrap();
    let normalized = model::normalize_pairing_code(&challenge.code).unwrap();
    h.app
        .telegram
        .try_complete_pairing(
            &normalized,
            model::PairedChat {
                chat_id: -100999,
                chat_type: "supergroup".into(),
                title: Some("Forum".into()),
                username: None,
                paired_by_user_id: 500,
                paired_at: model::now_ms(),
            },
            model::now_ms(),
        )
        .unwrap();

    // Two threads auto-mirrored into root chat -> plain text without reply_to_message must fail closed.
    let ta = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_tg_route_a",
        Some(json!({ "title": "Alpha", "kind": "question", "text": "Q Alpha" })),
    )
    .await
    .unwrap()
    .0["result"]["thread"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let tb = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_tg_route_b",
        Some(json!({ "title": "Beta", "kind": "question", "text": "Q Beta" })),
    )
    .await
    .unwrap()
    .0["result"]["thread"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    h.tg.wait_sent_count(2).await;

    h.tg.push_update(json!({
        "update_id": 20,
        "message": {
            "message_id": 600,
            "from": { "id": 500, "is_bot": false },
            "chat": { "id": -100999, "type": "supergroup" },
            "text": "Ambiguous answer"
        }
    }));
    let sent = h.tg.wait_sent_count(3).await;
    assert!(sent[2].text.contains("Reply directly to a specific CodeNomad message"));
    assert_eq!(sent[2].reply_to, Some(600));
    assert_eq!(sent[2].message_thread_id, None);
    assert!(h.oc.prompts.lock().unwrap().is_empty(), "ambiguous message must fail closed without prompting");

    // Bind thread A -> topic 10, thread B -> topic 20 via HTTP API.
    let (st, _, _) = call_tg_route(
        &h.app,
        Method::PUT,
        &format!("/api/telegram/bindings/{ta}"),
        principal.clone(),
        false,
        Some(json!({ "chatId": -100999, "messageThreadId": 10 })),
    )
    .await;
    assert_eq!(st, Status::OK);
    let (st, _, _) = call_tg_route(
        &h.app,
        Method::PUT,
        &format!("/api/telegram/bindings/{tb}"),
        principal.clone(),
        false,
        Some(json!({ "chatId": -100999, "messageThreadId": 20 })),
    )
    .await;
    assert_eq!(st, Status::OK);

    // Plain text in topic 20 routes strictly to ses_tg_route_b.
    h.tg.push_update(json!({
        "update_id": 21,
        "message": {
            "message_id": 601,
            "message_thread_id": 20,
            "from": { "id": 500, "is_bot": false },
            "chat": { "id": -100999, "type": "supergroup" },
            "text": "Answer for Beta topic"
        }
    }));
    let prompts = h.oc.wait_prompt_count(1).await;
    assert_eq!(prompts[0].session_id, "ses_tg_route_b");
    assert!(prompts[0].body["text"].as_str().unwrap().contains("Answer for Beta topic"));

    // Mid-flight revocation: pause deliver_reply inside PUT /environment, unpair chat via HTTP,
    // release gate -> deliver_reply must abort before POST /prompt.
    let (env_entered_tx, env_entered_rx) = tokio::sync::oneshot::channel();
    let (env_release_tx, env_release_rx) = tokio::sync::oneshot::channel();
    *h.oc.env_put_gate.lock().unwrap() = Some((env_entered_tx, env_release_rx));

    h.tg.push_update(json!({
        "update_id": 22,
        "message": {
            "message_id": 602,
            "message_thread_id": 10,
            "from": { "id": 500, "is_bot": false },
            "chat": { "id": -100999, "type": "supergroup" },
            "text": "Must abort on unpair"
        }
    }));
    tokio::time::timeout(Duration::from_secs(5), env_entered_rx).await.unwrap().unwrap();

    // Unpair the chat while delivery is in flight -> cancels chat Principal immediately.
    let (st, _, status_after) =
        call_tg_route(&h.app, Method::DELETE, "/api/telegram/chats/-100999", principal, false, None).await;
    assert_eq!(st, Status::OK);
    assert!(status_after["pairedChats"].as_array().unwrap().is_empty());

    env_release_tx.send(()).unwrap();
    // Wait for worker to report failure back to Telegram (4th sent message).
    let sent = h.tg.wait_sent_count(4).await;
    assert!(sent[3].text.contains("Could not deliver reply"));
    assert_eq!(
        h.oc.prompts.lock().unwrap().len(),
        1,
        "unpairing mid-flight must cancel chat Principal and block POST /prompt"
    );

    stop.cancel();
    assert!(worker.await.unwrap());
}
