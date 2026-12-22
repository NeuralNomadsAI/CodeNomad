use std::{sync::atomic::Ordering, time::Duration};

use axum::http::{Method, StatusCode as Status};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{
    model, run, store,
    tests::{VALID_APP_TOKEN, VALID_APP_TOKEN_2, VALID_BOT_TOKEN, VALID_BOT_TOKEN_2, call_slack_route, setup},
};
use crate::{
    auth::Principal,
    direct::{self, model::DeliveryStatus, store::ReplyInput},
};

#[tokio::test]
async fn bidirectional_mirror_choices_thread_reply_idempotency_and_echo_suppression() {
    let h = setup("sl-bidi").await;
    let principal = Principal(CancellationToken::new());
    let stop = CancellationToken::new();
    let worker = tokio::spawn(run(h.app.clone(), stop.clone()));

    let (st, _, _) = call_slack_route(
        &h.app,
        Method::PUT,
        "/api/slack/config",
        principal.clone(),
        false,
        Some(json!({
            "botToken": VALID_BOT_TOKEN,
            "appToken": VALID_APP_TOKEN,
            "enabled": true,
            "autoMirrorNewThreads": true
        })),
    )
    .await;
    assert_eq!(st, Status::OK);
    h.sl.wait_ws_connections(1).await;

    // Pair DM channel D0BIDI001 for user U0OWNER01.
    let (challenge, _) = h.app.slack.issue_pairing_code(model::now_ms()).unwrap();
    let normalized = model::normalize_pairing_code(&challenge.code).unwrap();
    assert!(matches!(
        h.app
            .slack
            .try_complete_pairing_at_epoch(
                None,
                &normalized,
                model::PairedChannel {
                    channel_id: "D0BIDI001".into(),
                    team_id: "T11111111".into(),
                    team_name: Some("CodeNomad Test".into()),
                    paired_by_user_id: "U0OWNER01".into(),
                    label: None,
                    paired_at: model::now_ms(),
                },
                model::now_ms(),
            )
            .unwrap(),
        store::PairingOutcome::Paired(_)
    ));

    // 1. Agent publishes Q1 with choices + sourceRef -> mirrored outbound with Block Kit buttons.
    let q1 = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_sl_a",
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

    let sent = h.sl.wait_sent_count(1).await;
    assert_eq!(sent[0].channel, "D0BIDI001");
    assert!(sent[0].text.contains("[Orion · Question]"));
    assert!(sent[0].text.contains("Approve deployment?"));
    assert_eq!(sent[0].buttons.len(), 2);
    let (_, approve_action_id, approve_token) = sent[0].buttons[0].clone();
    assert!(approve_action_id.starts_with("c:"));

    // 2a. BlockAction from a mismatched workspace team_id must be ignored (no prompt, no chat.update).
    h.sl.push_frame(json!({
        "envelope_id": "env_btn_wrong_team",
        "type": "interactive",
        "payload": {
            "type": "block_actions",
            "team": { "id": "T99999999" },
            "user": { "id": "U0OWNER01" },
            "channel": { "id": "D0BIDI001" },
            "message": { "ts": sent[0].ts, "text": sent[0].text },
            "actions": [
                { "action_id": approve_action_id, "value": approve_token }
            ]
        }
    }));
    h.sl.wait_ack("env_btn_wrong_team").await;
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(h.oc.prompts.lock().unwrap().is_empty(), "mismatched team_id block_actions must be rejected");

    // 2b. User clicks Approve button -> Socket Mode acks immediately, delivers ONCE, clears buttons via chat.update.
    h.sl.push_frame(json!({
        "envelope_id": "env_btn_1",
        "type": "interactive",
        "payload": {
            "type": "block_actions",
            "team": { "id": "T11111111" },
            "user": { "id": "U0OWNER01" },
            "channel": { "id": "D0BIDI001" },
            "message": { "ts": sent[0].ts, "text": sent[0].text },
            "actions": [
                { "action_id": approve_action_id, "value": approve_token }
            ]
        }
    }));
    h.sl.wait_ack("env_btn_1").await;
    let prompts = h.oc.wait_prompt_count(1).await;
    assert_eq!(prompts[0].session_id, "ses_sl_a");
    let prompt_text = prompts[0].body["text"].as_str().unwrap();
    assert!(prompt_text.contains("Approve"));
    assert!(prompt_text.contains("visa:V-42@v3"));

    let updated = h.sl.wait_updated_count(1).await;
    assert_eq!(updated[0].channel, "D0BIDI001");
    assert_eq!(updated[0].ts, sent[0].ts);
    assert!(updated[0].text.contains("Approve deployment?"));
    assert!(updated[0].blocks.iter().all(|b| b["type"] != "actions"), "chat.update must remove action buttons");

    let thread_after_q1 = h.app.direct.get_thread(&tid).unwrap();
    let user_reply = thread_after_q1.messages.last().unwrap();
    assert_eq!(user_reply.in_reply_to.as_deref(), Some(q1_id.as_str()));
    assert_eq!(user_reply.choice_id.as_deref(), Some("approve"));
    assert_eq!(user_reply.source_ref.as_ref().map(|s| s.id.as_str()), Some("V-42"));
    assert_eq!(user_reply.delivery.as_ref().map(|d| d.status), Some(DeliveryStatus::Delivered));

    // Double-click of same button with new envelope_id deduplicates (still 1 prompt).
    h.sl.push_frame(json!({
        "envelope_id": "env_btn_2",
        "type": "interactive",
        "payload": {
            "type": "block_actions",
            "team": { "id": "T11111111" },
            "user": { "id": "U0OWNER01" },
            "channel": { "id": "D0BIDI001" },
            "message": { "ts": sent[0].ts, "text": sent[0].text },
            "actions": [
                { "action_id": approve_action_id, "value": approve_token }
            ]
        }
    }));
    h.sl.wait_ack("env_btn_2").await;
    h.sl.wait_updated_count(2).await;
    assert_eq!(h.oc.prompts.lock().unwrap().len(), 1, "double-clicked choice must not double-deliver");

    // 3. Agent publishes Q2 -> mirrored as Slack message M2 (Slack reply from step 2 did NOT echo back).
    let q2 = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_sl_a",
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
    let sent = h.sl.wait_sent_count(2).await;
    assert!(sent[1].text.contains("Any release note?"));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !h.app.slack.is_direct_message_mirrored(&tid, &q2_id) {
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting for mirrored entry persistence");
        tokio::task::yield_now().await;
    }

    // User replies inside Q2's Slack thread -> routes with exact inReplyTo + sourceRef.
    h.sl.push_frame(json!({
        "envelope_id": "env_reply_1",
        "type": "events_api",
        "payload": {
            "team_id": "T11111111",
            "event": {
                "type": "message",
                "channel_type": "im",
                "channel": "D0BIDI001",
                "user": "U0OWNER01",
                "ts": "1700000501.000200",
                "thread_ts": sent[1].ts,
                "text": "Ship it"
            }
        }
    }));
    let prompts = h.oc.wait_prompt_count(2).await;
    assert!(prompts[1].body["text"].as_str().unwrap().contains("Ship it"));
    assert!(prompts[1].body["text"].as_str().unwrap().contains("visa:V-43@v1"));

    // Replay same (channel, ts) under new envelope_id -> idempotent (still 2 prompts).
    h.sl.push_frame(json!({
        "envelope_id": "env_reply_1_dup",
        "type": "events_api",
        "payload": {
            "team_id": "T11111111",
            "event": {
                "type": "message",
                "channel_type": "im",
                "channel": "D0BIDI001",
                "user": "U0OWNER01",
                "ts": "1700000501.000200",
                "thread_ts": sent[1].ts,
                "text": "Ship it"
            }
        }
    }));
    h.sl.wait_ack("env_reply_1_dup").await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(h.oc.prompts.lock().unwrap().len(), 2);
    let thread_after_q2 = h.app.direct.get_thread(&tid).unwrap();
    assert_eq!(thread_after_q2.messages.last().unwrap().in_reply_to.as_deref(), Some(q2_id.as_str()));

    // 4. Another external bridge reply (telegram:4242) must NOT fan out to Slack, while Desktop reply (None) DOES mirror.
    direct::submit_user_reply(
        &h.app,
        &principal,
        ReplyInput {
            thread_id: tid.clone(),
            text: "From Telegram".into(),
            in_reply_to: None,
            choice_id: None,
            source_ref: None,
            client_message_id: "tg-cross-1".into(),
            device_id: Some("telegram:4242".into()),
        },
    )
    .await
    .unwrap();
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
    let sent = h.sl.wait_sent_count(3).await;
    assert!(sent[2].text.contains("[Orion · You]"));
    assert!(sent[2].text.contains("Following up from Desktop"));
    assert!(!sent.iter().any(|m| m.text.contains("From Telegram")), "cross-bridge reply must not fan out");

    stop.cancel();
    assert!(worker.await.unwrap());
}

#[tokio::test]
async fn ambiguity_fails_closed_thread_binding_isolates_and_unpair_revokes_in_flight() {
    let h = setup("sl-routing-revoke").await;
    let principal = Principal(CancellationToken::new());
    let stop = CancellationToken::new();
    let worker = tokio::spawn(run(h.app.clone(), stop.clone()));

    let (st, _, _) = call_slack_route(
        &h.app,
        Method::PUT,
        "/api/slack/config",
        principal.clone(),
        false,
        Some(json!({
            "botToken": VALID_BOT_TOKEN,
            "appToken": VALID_APP_TOKEN,
            "enabled": true,
            "autoMirrorNewThreads": true
        })),
    )
    .await;
    assert_eq!(st, Status::OK);
    h.sl.wait_ws_connections(1).await;

    let (challenge, _) = h.app.slack.issue_pairing_code(model::now_ms()).unwrap();
    let normalized = model::normalize_pairing_code(&challenge.code).unwrap();
    h.app
        .slack
        .try_complete_pairing_at_epoch(
            None,
            &normalized,
            model::PairedChannel {
                channel_id: "D0ROUTE01".into(),
                team_id: "T11111111".into(),
                team_name: Some("CodeNomad Test".into()),
                paired_by_user_id: "U0OWNER01".into(),
                label: None,
                paired_at: model::now_ms(),
            },
            model::now_ms(),
        )
        .unwrap();

    // Two Direct threads auto-mirrored to DM root -> plain DM without thread_ts must fail closed.
    let ta = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_sl_route_a",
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
        "ses_sl_route_b",
        Some(json!({ "title": "Beta", "kind": "question", "text": "Q Beta" })),
    )
    .await
    .unwrap()
    .0["result"]["thread"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    h.sl.wait_sent_count(2).await;

    h.sl.push_frame(json!({
        "envelope_id": "env_ambig",
        "type": "events_api",
        "payload": {
            "team_id": "T11111111",
            "event": {
                "type": "message",
                "channel_type": "im",
                "channel": "D0ROUTE01",
                "user": "U0OWNER01",
                "ts": "1700000600.000100",
                "text": "Ambiguous answer"
            }
        }
    }));
    let sent = h.sl.wait_sent_count(3).await;
    assert!(sent[2].text.contains("Reply inside the agent's Slack thread"));
    assert!(h.oc.prompts.lock().unwrap().is_empty(), "ambiguous DM must fail closed without prompting");

    // Bind thread A via createThread: true -> creates root header message and binds its ts.
    let (st, _, status_a) = call_slack_route(
        &h.app,
        Method::PUT,
        &format!("/api/slack/bindings/{ta}"),
        principal.clone(),
        false,
        Some(json!({ "channelId": "D0ROUTE01", "createThread": true })),
    )
    .await;
    assert_eq!(st, Status::OK);
    let sent = h.sl.wait_sent_count(4).await;
    let ta_thread_ts = sent[3].ts.clone();
    assert!(sent[3].text.contains("Alpha"));
    assert_eq!(
        status_a["bindings"].as_array().unwrap().iter().find(|b| b["threadId"] == ta).unwrap()["threadTs"].as_str(),
        Some(ta_thread_ts.as_str())
    );

    // Bind thread B to an explicit Slack thread_ts.
    let tb_thread_ts = "1700000020.000200";
    let (st, _, _) = call_slack_route(
        &h.app,
        Method::PUT,
        &format!("/api/slack/bindings/{tb}"),
        principal.clone(),
        false,
        Some(json!({ "channelId": "D0ROUTE01", "threadTs": tb_thread_ts })),
    )
    .await;
    assert_eq!(st, Status::OK);

    // POST /api/slack/test for bound thread B posts inside thread B's Slack thread.
    let (st, _, test_resp) = call_slack_route(
        &h.app,
        Method::POST,
        "/api/slack/test",
        principal.clone(),
        false,
        Some(json!({ "threadId": tb })),
    )
    .await;
    assert_eq!(st, Status::OK);
    assert_eq!(test_resp["threadTs"].as_str(), Some(tb_thread_ts));
    let sent = h.sl.wait_sent_count(5).await;
    assert_eq!(sent[4].thread_ts.as_deref(), Some(tb_thread_ts));

    // Plain reply inside thread B's Slack thread routes strictly to ses_sl_route_b.
    h.sl.push_frame(json!({
        "envelope_id": "env_thread_b",
        "type": "events_api",
        "payload": {
            "team_id": "T11111111",
            "event": {
                "type": "message",
                "channel_type": "im",
                "channel": "D0ROUTE01",
                "user": "U0OWNER01",
                "ts": "1700000601.000100",
                "thread_ts": tb_thread_ts,
                "text": "Answer for Beta thread"
            }
        }
    }));
    let prompts = h.oc.wait_prompt_count(1).await;
    assert_eq!(prompts[0].session_id, "ses_sl_route_b");
    assert!(prompts[0].body["text"].as_str().unwrap().contains("Answer for Beta thread"));

    // Mid-flight revocation: pause deliver_reply in PUT /environment, unpair DM via HTTP,
    // release gate -> deliver_reply must abort before POST /prompt.
    let (env_entered_tx, env_entered_rx) = tokio::sync::oneshot::channel();
    let (env_release_tx, env_release_rx) = tokio::sync::oneshot::channel();
    *h.oc.env_put_gate.lock().unwrap() = Some((env_entered_tx, env_release_rx));

    h.sl.push_frame(json!({
        "envelope_id": "env_revoke_inflight",
        "type": "events_api",
        "payload": {
            "team_id": "T11111111",
            "event": {
                "type": "message",
                "channel_type": "im",
                "channel": "D0ROUTE01",
                "user": "U0OWNER01",
                "ts": "1700000602.000100",
                "thread_ts": ta_thread_ts,
                "text": "Must abort on unpair"
            }
        }
    }));
    tokio::time::timeout(Duration::from_secs(5), env_entered_rx).await.unwrap().unwrap();

    let (st, _, status_after) =
        call_slack_route(&h.app, Method::DELETE, "/api/slack/channels/D0ROUTE01", principal, false, None).await;
    assert_eq!(st, Status::OK);
    assert!(status_after["pairedChannels"].as_array().unwrap().is_empty());

    env_release_tx.send(()).unwrap();
    let sent = h.sl.wait_sent_count(6).await;
    assert!(sent[5].text.contains("Could not deliver reply"));
    assert_eq!(
        h.oc.prompts.lock().unwrap().len(),
        1,
        "unpairing mid-flight must cancel DM Principal and block POST /prompt"
    );

    stop.cancel();
    assert!(worker.await.unwrap());
}

#[tokio::test]
async fn socket_disconnect_reconnects_and_shutdown_revokes_in_flight_delivery() {
    let h = setup("sl-reconnect-shutdown").await;
    let principal = Principal(CancellationToken::new());
    let stop = CancellationToken::new();
    let worker = tokio::spawn(run(h.app.clone(), stop.clone()));

    let (st, _, _) = call_slack_route(
        &h.app,
        Method::PUT,
        "/api/slack/config",
        principal.clone(),
        false,
        Some(json!({
            "botToken": VALID_BOT_TOKEN,
            "appToken": VALID_APP_TOKEN,
            "enabled": true,
            "autoMirrorNewThreads": true
        })),
    )
    .await;
    assert_eq!(st, Status::OK);
    h.sl.wait_ws_connections(1).await;

    let (challenge, _) = h.app.slack.issue_pairing_code(model::now_ms()).unwrap();
    let normalized = model::normalize_pairing_code(&challenge.code).unwrap();
    h.app
        .slack
        .try_complete_pairing_at_epoch(
            None,
            &normalized,
            model::PairedChannel {
                channel_id: "D0RECON01".into(),
                team_id: "T11111111".into(),
                team_name: Some("CodeNomad Test".into()),
                paired_by_user_id: "U0OWNER01".into(),
                label: None,
                paired_at: model::now_ms(),
            },
            model::now_ms(),
        )
        .unwrap();

    let tid = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_sl_recon",
        Some(json!({ "title": "ReconTest", "kind": "question", "text": "Ready?" })),
    )
    .await
    .unwrap()
    .0["result"]["thread"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let sent = h.sl.wait_sent_count(1).await;
    let root_ts = sent[0].ts.clone();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !h.app.slack.is_direct_message_mirrored(&tid, h.app.direct.get_thread(&tid).unwrap().messages[0].id.as_str())
    {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::task::yield_now().await;
    }

    // 1. Send Socket Mode `disconnect` (refresh_requested) -> supervisor reconnects cleanly.
    let opens_before = h.sl.open_count.load(Ordering::SeqCst);
    h.sl.push_frame(json!({ "type": "disconnect", "reason": "refresh_requested" }));
    h.sl.wait_ws_connections(2).await;
    assert!(h.sl.open_count.load(Ordering::SeqCst) > opens_before);

    // 2. Pause an inbound delivery on the new socket, then cancel shutdown -> must revoke before POST /prompt.
    let (env_entered_tx, env_entered_rx) = tokio::sync::oneshot::channel();
    let (env_release_tx, env_release_rx) = tokio::sync::oneshot::channel();
    *h.oc.env_put_gate.lock().unwrap() = Some((env_entered_tx, env_release_rx));

    h.sl.push_frame(json!({
        "envelope_id": "env_after_reconnect",
        "type": "events_api",
        "payload": {
            "team_id": "T11111111",
            "event": {
                "type": "message",
                "channel_type": "im",
                "channel": "D0RECON01",
                "user": "U0OWNER01",
                "ts": "1700000700.000100",
                "thread_ts": root_ts,
                "text": "Interrupted by shutdown"
            }
        }
    }));
    h.sl.wait_ack("env_after_reconnect").await;
    tokio::time::timeout(Duration::from_secs(5), env_entered_rx).await.unwrap().unwrap();

    stop.cancel();
    env_release_tx.send(()).unwrap();
    assert!(worker.await.unwrap());
    assert!(
        h.oc.prompts.lock().unwrap().is_empty(),
        "graceful shutdown must revoke active Slack Principal before POST /prompt"
    );
}

#[tokio::test]
async fn metadata_update_keeps_socket_open_while_disable_and_rotation_reset_running() {
    let h = setup("sl-lifecycle").await;
    let principal = Principal(CancellationToken::new());
    let stop = CancellationToken::new();
    let worker = tokio::spawn(run(h.app.clone(), stop.clone()));

    let (st, _, _) = call_slack_route(
        &h.app,
        Method::PUT,
        "/api/slack/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_BOT_TOKEN, "appToken": VALID_APP_TOKEN, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::OK);
    h.sl.wait_ws_connections(1).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !h.app.slack.status(model::now_ms()).unwrap().running {
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting for running=true after hello");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let (challenge, _) = h.app.slack.issue_pairing_code(model::now_ms()).unwrap();
    let normalized = model::normalize_pairing_code(&challenge.code).unwrap();
    h.app
        .slack
        .try_complete_pairing_at_epoch(
            None,
            &normalized,
            model::PairedChannel {
                channel_id: "D0META001".into(),
                team_id: "T11111111".into(),
                team_name: Some("CodeNomad Test".into()),
                paired_by_user_id: "U0OWNER01".into(),
                label: None,
                paired_at: model::now_ms(),
            },
            model::now_ms(),
        )
        .unwrap();

    // 1. Metadata-only config update must NOT tear down the live WebSocket or clear running.
    let (st, _, body) = call_slack_route(
        &h.app,
        Method::PUT,
        "/api/slack/config",
        principal.clone(),
        false,
        Some(json!({ "autoMirrorNewThreads": true, "defaultChannelId": "D0META001" })),
    )
    .await;
    assert_eq!(st, Status::OK);
    assert_eq!(body["running"], true);
    assert_eq!(body["autoMirrorNewThreads"], true);
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(
        h.sl.ws_connections.load(Ordering::SeqCst),
        1,
        "metadata-only update must keep existing Socket Mode WebSocket open"
    );

    // 2. Rotating tokens immediately returns running=false, then worker reconnects with new credentials.
    let (st, _, body) = call_slack_route(
        &h.app,
        Method::PUT,
        "/api/slack/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_BOT_TOKEN_2, "appToken": VALID_APP_TOKEN_2 })),
    )
    .await;
    assert_eq!(st, Status::OK);
    assert_eq!(body["running"], false, "token rotation must immediately report running=false");
    assert_eq!(body["teamId"], "T22222222");
    h.sl.wait_ws_connections(2).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !h.app.slack.status(model::now_ms()).unwrap().running {
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting for running=true after rotation");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // 3. Disabling the bridge immediately returns running=false.
    let (st, _, body) =
        call_slack_route(&h.app, Method::PUT, "/api/slack/config", principal, false, Some(json!({ "enabled": false })))
            .await;
    assert_eq!(st, Status::OK);
    assert_eq!(body["enabled"], false);
    assert_eq!(body["running"], false, "disabling bridge must immediately report running=false");

    stop.cancel();
    assert!(worker.await.unwrap());
}
