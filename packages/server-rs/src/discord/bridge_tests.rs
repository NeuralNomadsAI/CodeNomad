use std::{sync::atomic::Ordering, time::Duration};

use axum::http::{Method, StatusCode as Status};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{
    model, run, store,
    tests::{BOT1_ID, BOT2_ID, VALID_TOKEN, VALID_TOKEN_BOT2, call_dc_route, setup},
};
use crate::{
    auth::Principal,
    direct::{self, model::DeliveryStatus, store::ReplyInput},
};

const DM_CH: &str = "900100200300400501";
const GUILD_CH: &str = "900100200300400502";
const GUILD_ID: &str = "800100200300400500";
const OWNER_USER_ID: &str = "500100200300400501";

fn pair_channel(
    app: &crate::Shared,
    channel_id: &str,
    channel_type: &str,
    guild_id: Option<&str>,
    name: Option<&str>,
    user_id: &str,
) {
    let (challenge, _) = app.discord.issue_pairing_code(model::now_ms()).unwrap();
    let normalized = model::normalize_pairing_code(&challenge.code).unwrap();
    assert!(matches!(
        app.discord
            .try_complete_pairing_at_epoch(
                None,
                &normalized,
                model::PairedChannel {
                    channel_id: channel_id.into(),
                    channel_type: channel_type.into(),
                    guild_id: guild_id.map(str::to_owned),
                    name: name.map(str::to_owned),
                    paired_by_user_id: user_id.into(),
                    paired_by_username: Some("owner".into()),
                    paired_at: model::now_ms(),
                },
                model::now_ms(),
            )
            .unwrap(),
        store::PairingOutcome::Paired(_)
    ));
}

#[tokio::test]
async fn bidirectional_mirror_buttons_reply_idempotency_and_echo_suppression() {
    let h = setup("dc-bidi").await;
    let principal = Principal(CancellationToken::new());
    let stop = CancellationToken::new();
    let worker = tokio::spawn(run(h.app.clone(), stop.clone()));

    let (st, _, _) = call_dc_route(
        &h.app,
        Method::PUT,
        "/api/discord/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_TOKEN, "enabled": true, "autoMirrorNewThreads": true })),
    )
    .await;
    assert_eq!(st, Status::OK);
    h.dc.wait_ready_count(1).await;

    pair_channel(&h.app, DM_CH, "dm", None, None, OWNER_USER_ID);

    // 1. Agent publishes Q1 with choices + sourceRef -> mirrored outbound with Discord buttons.
    let q1 = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_dc_a",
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

    let sent = h.dc.wait_sent_count(1).await;
    assert_eq!(sent[0].channel_id, DM_CH);
    assert!(sent[0].content.contains("[Orion · Question]"));
    assert!(sent[0].content.contains("Approve deployment?"));
    assert_eq!(sent[0].buttons.len(), 2);
    assert_eq!(sent[0].buttons[0].0, "Approve");
    let approve_custom_id = sent[0].buttons[0].1.clone();
    assert!(approve_custom_id.len() <= 100);

    // 2. User clicks Approve button -> delivers once to OpenCode with inReplyTo, choiceId, sourceRef.
    h.dc.push_dispatch(
        "INTERACTION_CREATE",
        json!({
            "id": "990011223344556601",
            "token": "synth_inter_token_1",
            "type": 3,
            "channel_id": DM_CH,
            "user": { "id": OWNER_USER_ID, "username": "owner", "bot": false },
            "message": { "id": sent[0].message_id, "channel_id": DM_CH },
            "data": { "custom_id": approve_custom_id, "component_type": 2 }
        }),
    );
    let prompts = h.oc.wait_prompt_count(1).await;
    assert_eq!(prompts[0].session_id, "ses_dc_a");
    let prompt_text = prompts[0].body["text"].as_str().unwrap();
    assert!(prompt_text.contains("Approve"));
    assert!(prompt_text.contains("visa:V-42@v3"));

    let cbs = h.dc.wait_interaction_cb_count(1).await;
    assert_eq!(cbs[0].interaction_id, "990011223344556601");
    assert_eq!(cbs[0].kind, 6, "interaction must acknowledge immediately with DeferredUpdateMessage");

    let cleared = h.dc.wait_cleared_components(1).await;
    assert_eq!(cleared[0], (DM_CH.to_owned(), sent[0].message_id.clone()));

    let thread_after_q1 = h.app.direct.get_thread(&tid).unwrap();
    let user_reply = thread_after_q1.messages.last().unwrap();
    assert_eq!(user_reply.in_reply_to.as_deref(), Some(q1_id.as_str()));
    assert_eq!(user_reply.choice_id.as_deref(), Some("approve"));
    assert_eq!(user_reply.source_ref.as_ref().map(|s| s.id.as_str()), Some("V-42"));
    assert_eq!(user_reply.delivery.as_ref().map(|d| d.status), Some(DeliveryStatus::Delivered));

    // Double-click of the same button with a new interaction.id must deduplicate (still 1 prompt).
    h.dc.push_dispatch(
        "INTERACTION_CREATE",
        json!({
            "id": "990011223344556602",
            "token": "synth_inter_token_2",
            "type": 3,
            "channel_id": DM_CH,
            "user": { "id": OWNER_USER_ID, "username": "owner", "bot": false },
            "message": { "id": sent[0].message_id, "channel_id": DM_CH },
            "data": { "custom_id": approve_custom_id, "component_type": 2 }
        }),
    );
    let cbs = h.dc.wait_interaction_cb_count(2).await;
    assert_eq!(cbs[1].kind, 6);
    assert_eq!(h.oc.prompts.lock().unwrap().len(), 1, "double-clicked choice must not double-deliver");

    // Clicking the other button ("Hold") after Q1 is already answered clears components without prompting.
    let hold_custom_id = sent[0].buttons[1].1.clone();
    h.dc.push_dispatch(
        "INTERACTION_CREATE",
        json!({
            "id": "990011223344556603",
            "token": "synth_inter_token_3",
            "type": 3,
            "channel_id": DM_CH,
            "user": { "id": OWNER_USER_ID, "username": "owner", "bot": false },
            "message": { "id": sent[0].message_id, "channel_id": DM_CH },
            "data": { "custom_id": hold_custom_id, "component_type": 2 }
        }),
    );
    let cbs = h.dc.wait_interaction_cb_count(3).await;
    assert_eq!(cbs[2].kind, 7, "answered question must respond with UpdateClearComponents");
    assert_eq!(h.oc.prompts.lock().unwrap().len(), 1);

    // 3. Agent publishes Q2 -> mirrored as Discord message M2 -> user replies via message_reference.
    let q2 = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_dc_a",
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
    // Discord reply from step 2 must NOT have echoed back, so M2 is sent[1].
    let sent = h.dc.wait_sent_count(2).await;
    assert!(sent[1].content.contains("Any release note?"));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !h.app.discord.is_direct_message_mirrored(&tid, &q2_id) {
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting for mirrored entry persistence");
        tokio::task::yield_now().await;
    }

    h.dc.push_dispatch(
        "MESSAGE_CREATE",
        json!({
            "id": "770011223344556601",
            "channel_id": DM_CH,
            "author": { "id": OWNER_USER_ID, "username": "owner", "bot": false },
            "content": "Ship it",
            "message_reference": { "channel_id": DM_CH, "message_id": sent[1].message_id }
        }),
    );
    let prompts = h.oc.wait_prompt_count(2).await;
    assert!(prompts[1].body["text"].as_str().unwrap().contains("Ship it"));
    assert!(prompts[1].body["text"].as_str().unwrap().contains("visa:V-43@v1"));

    // Replay same (channel_id, message_id) -> idempotent, still 2 prompts.
    h.dc.push_dispatch(
        "MESSAGE_CREATE",
        json!({
            "id": "770011223344556601",
            "channel_id": DM_CH,
            "author": { "id": OWNER_USER_ID, "username": "owner", "bot": false },
            "content": "Ship it",
            "message_reference": { "channel_id": DM_CH, "message_id": sent[1].message_id }
        }),
    );
    // Send a Desktop human reply afterwards to synchronize the worker loop and verify outbound mirror.
    let desktop_out = direct::submit_user_reply(
        &h.app,
        &principal,
        ReplyInput {
            thread_id: tid.clone(),
            text: "Following up from Desktop".into(),
            in_reply_to: None,
            choice_id: None,
            source_ref: None,
            client_message_id: "desktop-cid-dc-1".into(),
            device_id: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(desktop_out.message.delivery.as_ref().map(|d| d.status), Some(DeliveryStatus::Delivered));
    let sent = h.dc.wait_sent_count(3).await;
    assert!(sent[2].content.contains("[Orion · You]"));
    assert!(sent[2].content.contains("Following up from Desktop"));
    assert_eq!(h.oc.prompts.lock().unwrap().len(), 3, "replayed Discord message must not produce extra prompt");

    let thread_after = h.app.direct.get_thread(&tid).unwrap();
    let dc_reply = thread_after.messages.iter().find(|m| m.text == "Ship it").unwrap();
    assert_eq!(dc_reply.in_reply_to.as_deref(), Some(q2_id.as_str()));

    stop.cancel();
    assert!(worker.await.unwrap());
}

#[tokio::test]
async fn ambiguity_fails_closed_binding_isolates_and_unpair_revokes_in_flight() {
    let h = setup("dc-routing-revoke").await;
    let principal = Principal(CancellationToken::new());
    let stop = CancellationToken::new();
    let worker = tokio::spawn(run(h.app.clone(), stop.clone()));

    let (st, _, _) = call_dc_route(
        &h.app,
        Method::PUT,
        "/api/discord/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_TOKEN, "enabled": true, "autoMirrorNewThreads": true })),
    )
    .await;
    assert_eq!(st, Status::OK);
    h.dc.wait_ready_count(1).await;

    pair_channel(&h.app, DM_CH, "dm", None, None, OWNER_USER_ID);
    pair_channel(&h.app, GUILD_CH, "guild_text", Some(GUILD_ID), Some("ops"), OWNER_USER_ID);

    // Two threads auto-mirrored into default DM channel -> plain text without message_reference fails closed.
    let ta = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_dc_route_a",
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
        "ses_dc_route_b",
        Some(json!({ "title": "Beta", "kind": "question", "text": "Q Beta" })),
    )
    .await
    .unwrap()
    .0["result"]["thread"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    h.dc.wait_sent_count(2).await;

    h.dc.push_dispatch(
        "MESSAGE_CREATE",
        json!({
            "id": "770022334455667701",
            "channel_id": DM_CH,
            "author": { "id": OWNER_USER_ID, "username": "owner", "bot": false },
            "content": "Ambiguous answer"
        }),
    );
    let sent = h.dc.wait_sent_count(3).await;
    assert!(sent[2].content.contains("Reply directly to a specific CodeNomad message"));
    assert_eq!(sent[2].reply_to.as_deref(), Some("770022334455667701"));
    assert!(h.oc.prompts.lock().unwrap().is_empty(), "ambiguous message must fail closed without prompting");

    // Bind thread B to the isolated guild channel via HTTP API.
    let (st, _, _) = call_dc_route(
        &h.app,
        Method::PUT,
        &format!("/api/discord/bindings/{tb}"),
        principal.clone(),
        false,
        Some(json!({ "channelId": GUILD_CH })),
    )
    .await;
    assert_eq!(st, Status::OK);

    // Mentioning the bot in the bound guild channel strips the leading mention and routes strictly to Beta.
    h.dc.push_dispatch(
        "MESSAGE_CREATE",
        json!({
            "id": "770022334455667702",
            "channel_id": GUILD_CH,
            "guild_id": GUILD_ID,
            "author": { "id": OWNER_USER_ID, "username": "owner", "bot": false },
            "content": format!("<@{BOT1_ID}> Answer for Beta channel")
        }),
    );
    let prompts = h.oc.wait_prompt_count(1).await;
    assert_eq!(prompts[0].session_id, "ses_dc_route_b");
    let text = prompts[0].body["text"].as_str().unwrap();
    assert!(text.contains("Answer for Beta channel"));
    assert!(!text.contains(BOT1_ID), "leading bot mention should be stripped");

    // Unpaired stranger in paired guild channel is silently ignored.
    h.dc.push_dispatch(
        "MESSAGE_CREATE",
        json!({
            "id": "770022334455667703",
            "channel_id": GUILD_CH,
            "guild_id": GUILD_ID,
            "author": { "id": "999999999999999999", "username": "stranger", "bot": false },
            "content": "Unauthorized command"
        }),
    );

    // Mid-flight revocation: pause deliver_reply inside PUT /environment, unpair channel via HTTP,
    // release gate -> deliver_reply must abort before POST /prompt.
    let (env_entered_rx, env_release_tx) = h.oc.block_next_env_put();
    h.dc.push_dispatch(
        "MESSAGE_CREATE",
        json!({
            "id": "770022334455667704",
            "channel_id": GUILD_CH,
            "guild_id": GUILD_ID,
            "author": { "id": OWNER_USER_ID, "username": "owner", "bot": false },
            "content": "Must abort on unpair"
        }),
    );
    tokio::time::timeout(Duration::from_secs(5), env_entered_rx).await.unwrap().unwrap();

    let (st, _, status_after) =
        call_dc_route(&h.app, Method::DELETE, &format!("/api/discord/channels/{GUILD_CH}"), principal, false, None)
            .await;
    assert_eq!(st, Status::OK);
    assert_eq!(status_after["pairedChannels"].as_array().unwrap().len(), 1);
    assert_eq!(status_after["pairedChannels"][0]["channelId"].as_str(), Some(DM_CH));

    env_release_tx.send(()).unwrap();
    let sent = h.dc.wait_sent_count(4).await;
    assert!(sent[3].content.contains("Could not deliver reply"));
    assert_eq!(
        h.oc.prompts.lock().unwrap().len(),
        1,
        "unpairing mid-flight must cancel channel Principal and block POST /prompt"
    );
    assert!(!ta.is_empty());

    stop.cancel();
    assert!(worker.await.unwrap());
}

#[tokio::test]
async fn gateway_resume_invalid_session_bot_switch_and_fatal_close_handling() {
    let h = setup("dc-gateway-lifecycle").await;
    let principal = Principal(CancellationToken::new());
    let stop = CancellationToken::new();
    let worker = tokio::spawn(run(h.app.clone(), stop.clone()));

    let (st, _, _) = call_dc_route(
        &h.app,
        Method::PUT,
        "/api/discord/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_TOKEN, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::OK);
    h.dc.wait_ready_count(1).await;

    // 1. Verify non-privileged intents only: GUILD_MESSAGES (1<<9) | DIRECT_MESSAGES (1<<12) = 4608.
    let intents = h.dc.identified_intents.lock().unwrap().clone();
    assert_eq!(intents, vec![(1 << 9) | (1 << 12)]);

    // 2. Reconnect (op 7) -> worker must RESUME (op 6) with previous session_id and sequence.
    h.dc.push_gateway_frame(json!({ "op": 7, "d": null }));
    h.dc.wait_resumed_count(1).await;
    let resumed = h.dc.resumed_sessions.lock().unwrap().clone();
    assert_eq!(resumed.len(), 1);
    assert_eq!(resumed[0].0, "synth_sess_1");
    assert!(resumed[0].1.is_some());

    // 3. Invalid Session non-resumable (op 9, d: false) -> worker drops resume state and re-IDENTIFYs.
    h.dc.push_gateway_frame(json!({ "op": 9, "d": false }));
    h.dc.wait_ready_count(2).await;

    // 4. Switching bot token resets gateway state & epoch cleanly and connects as BOT2.
    let (st, _, status_bot2) = call_dc_route(
        &h.app,
        Method::PUT,
        "/api/discord/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_TOKEN_BOT2, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::OK);
    assert_eq!(status_bot2["botId"].as_str(), Some(BOT2_ID));
    h.dc.wait_ready_count(3).await;

    // 5. Fatal close code 4004 halts retries cleanly and surfaces error in status.
    h.dc.fail_gateway_unauthorized.store(true, Ordering::SeqCst);
    let (st, _, _) = call_dc_route(
        &h.app,
        Method::PUT,
        "/api/discord/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_TOKEN, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::OK);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let status = h.app.discord.status(model::now_ms()).unwrap();
        if !status.running
            && status.last_error.as_deref().is_some_and(|e| e.contains("authentication failed") || e.contains("4004"))
        {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting for fatal 4004 close handling");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    stop.cancel();
    assert!(worker.await.unwrap());
}

async fn wait_running(app: &crate::Shared, expected: bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if app.discord.status(model::now_ms()).unwrap().running == expected {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting for discord running={expected}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn stale_resume_url_falls_back_to_gateway_bot_and_config_transitions_running_state() {
    let h = setup("dc-stale-resume-running").await;
    let principal = Principal(CancellationToken::new());
    let stop = CancellationToken::new();
    let worker = tokio::spawn(run(h.app.clone(), stop.clone()));

    // Allocate and immediately drop a loopback listener to obtain a guaranteed-closed port
    // representing a retired `resume_gateway_url`.
    let dead_port = {
        let tmp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        tmp.local_addr().unwrap().port()
    };
    *h.dc.next_resume_gateway_url.lock().unwrap() = Some(format!("ws://127.0.0.1:{dead_port}"));

    let (st, _, _) = call_dc_route(
        &h.app,
        Method::PUT,
        "/api/discord/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_TOKEN, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::OK);
    h.dc.wait_ready_count(1).await;
    wait_running(&h.app, true).await;
    // 1 call during PUT /config verification + 1 call by the Gateway loop on initial connect.
    let gw_calls_after_ready = h.dc.gateway_bot_calls.load(Ordering::SeqCst);
    assert_eq!(gw_calls_after_ready, 2);

    // 1. Metadata-only update must NOT tear down the live Gateway connection or flip `running`.
    let (st, _, meta_status) = call_dc_route(
        &h.app,
        Method::PUT,
        "/api/discord/config",
        principal.clone(),
        false,
        Some(json!({ "autoMirrorNewThreads": true })),
    )
    .await;
    assert_eq!(st, Status::OK);
    assert_eq!(meta_status["running"], json!(true));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(h.dc.ready_count.load(Ordering::SeqCst), 1, "metadata update must not reconnect Gateway");
    assert_eq!(h.dc.gateway_bot_calls.load(Ordering::SeqCst), gw_calls_after_ready);

    // 2. Reconnect (op 7) tries the retired `resume_gateway_url` -> fails before RESUMED ->
    //    clears `resume_state`, fetches fresh URL via `GET /gateway/bot`, and re-IDENTIFYs.
    h.dc.push_gateway_frame(json!({ "op": 7, "d": null }));
    h.dc.wait_ready_count(2).await;
    wait_running(&h.app, true).await;
    assert!(
        h.dc.gateway_bot_calls.load(Ordering::SeqCst) > gw_calls_after_ready,
        "stale resume_gateway_url failure must fall back to GET /gateway/bot"
    );

    // 3. Disabling the bridge immediately reports `running: false` in the HTTP response.
    let (st, _, disabled_status) = call_dc_route(
        &h.app,
        Method::PUT,
        "/api/discord/config",
        principal.clone(),
        false,
        Some(json!({ "enabled": false })),
    )
    .await;
    assert_eq!(st, Status::OK);
    assert_eq!(disabled_status["enabled"], json!(false));
    assert_eq!(disabled_status["running"], json!(false), "disabling must immediately clear running");

    // 4. Re-enable, wait for READY, then rotate bot token -> immediately reports `running: false`
    //    until the new Gateway session reaches READY.
    let (st, _, _) = call_dc_route(
        &h.app,
        Method::PUT,
        "/api/discord/config",
        principal.clone(),
        false,
        Some(json!({ "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::OK);
    h.dc.wait_ready_count(3).await;
    wait_running(&h.app, true).await;

    let (st, _, rotated_status) = call_dc_route(
        &h.app,
        Method::PUT,
        "/api/discord/config",
        principal,
        false,
        Some(json!({ "botToken": VALID_TOKEN_BOT2, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::OK);
    assert_eq!(rotated_status["botId"].as_str(), Some(BOT2_ID));
    assert_eq!(rotated_status["running"], json!(false), "token rotation must immediately clear running");
    h.dc.wait_ready_count(4).await;
    wait_running(&h.app, true).await;

    stop.cancel();
    assert!(worker.await.unwrap());
}

#[tokio::test]
async fn gateway_pairing_bot_rejection_commands_cross_bridge_echo_and_invalid_reference() {
    let h = setup("dc-gw-pair-cmds-echo").await;
    let principal = Principal(CancellationToken::new());
    let stop = CancellationToken::new();
    let worker = tokio::spawn(run(h.app.clone(), stop.clone()));

    let (st, _, _) = call_dc_route(
        &h.app,
        Method::PUT,
        "/api/discord/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_TOKEN, "enabled": true, "autoMirrorNewThreads": true })),
    )
    .await;
    assert_eq!(st, Status::OK);
    h.dc.wait_ready_count(1).await;

    // 1. Issue a one-time pairing code via HTTP.
    let (st, _, pair_body) =
        call_dc_route(&h.app, Method::POST, "/api/discord/pairing", principal.clone(), false, None).await;
    assert_eq!(st, Status::OK);
    let code = pair_body["code"].as_str().unwrap().to_owned();

    // Bot author attempting `!pair <CODE>` must be ignored (challenge preserved, 0 paired channels).
    h.dc.push_dispatch(
        "MESSAGE_CREATE",
        json!({
            "id": "770033445566778801",
            "channel_id": DM_CH,
            "author": { "id": "555555555555555555", "username": "other_bot", "bot": true },
            "content": format!("!pair {code}")
        }),
    );

    // Human user sending `!pair <CODE>` completes pairing over the Gateway.
    h.dc.push_dispatch(
        "MESSAGE_CREATE",
        json!({
            "id": "770033445566778802",
            "channel_id": DM_CH,
            "author": { "id": OWNER_USER_ID, "username": "owner", "bot": false },
            "content": format!("!pair {code}")
        }),
    );
    let sent = h.dc.wait_sent_count(1).await;
    assert!(sent[0].content.contains("Paired with CodeNomad Direct channel."));
    assert_eq!(sent[0].reply_to.as_deref(), Some("770033445566778802"));
    let status = h.app.discord.status(model::now_ms()).unwrap();
    assert_eq!(status.paired_channels.len(), 1);
    assert_eq!(status.paired_channels[0].channel_id, DM_CH);
    assert_eq!(status.paired_channels[0].paired_by_user_id, OWNER_USER_ID);

    // 2. Publish an agent message -> mirrored to Discord; `!threads` lists it.
    let q1 = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_dc_cmd_a",
        Some(json!({ "title": "ReleaseWatch", "kind": "question", "text": "Ready to tag?" })),
    )
    .await
    .unwrap()
    .0;
    let tid = q1["result"]["thread"]["id"].as_str().unwrap().to_owned();
    let q1_id = q1["result"]["message"]["id"].as_str().unwrap().to_owned();
    let sent = h.dc.wait_sent_count(2).await;
    assert!(sent[1].content.contains("Ready to tag?"));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !h.app.discord.is_direct_message_mirrored(&tid, &q1_id) {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::task::yield_now().await;
    }

    h.dc.push_dispatch(
        "MESSAGE_CREATE",
        json!({
            "id": "770033445566778803",
            "channel_id": DM_CH,
            "author": { "id": OWNER_USER_ID, "username": "owner", "bot": false },
            "content": "!threads"
        }),
    );
    let sent = h.dc.wait_sent_count(3).await;
    assert!(sent[2].content.contains("Direct threads:"));
    assert!(sent[2].content.contains("ReleaseWatch"));

    // 3. Cross-bridge echo suppression: replies from `telegram:` and `slack:` devices must NOT
    //    mirror to Discord, while a native Desktop reply (`device_id: None`) MUST mirror.
    for (idx, device_id) in ["telegram:4242", "slack:C99999"].iter().enumerate() {
        let out = direct::submit_user_reply(
            &h.app,
            &principal,
            ReplyInput {
                thread_id: tid.clone(),
                text: format!("Cross-bridge reply {idx}"),
                in_reply_to: None,
                choice_id: None,
                source_ref: None,
                client_message_id: format!("cross-bridge-cid-{idx}"),
                device_id: Some((*device_id).to_owned()),
            },
        )
        .await
        .unwrap();
        assert_eq!(out.message.delivery.as_ref().map(|d| d.status), Some(DeliveryStatus::Delivered));
    }
    let desktop_out = direct::submit_user_reply(
        &h.app,
        &principal,
        ReplyInput {
            thread_id: tid.clone(),
            text: "Native desktop reply".into(),
            in_reply_to: None,
            choice_id: None,
            source_ref: None,
            client_message_id: "desktop-echo-check-1".into(),
            device_id: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(desktop_out.message.delivery.as_ref().map(|d| d.status), Some(DeliveryStatus::Delivered));
    let sent = h.dc.wait_sent_count(4).await;
    assert!(sent[3].content.contains("Native desktop reply"));
    assert!(
        !sent.iter().any(|m| m.content.contains("Cross-bridge reply")),
        "telegram/slack bridge replies must never echo to Discord"
    );

    // 4. Unknown and cross-channel `message_reference` must fail closed without prompting OpenCode.
    let prompts_before = h.oc.prompts.lock().unwrap().len();
    h.dc.push_dispatch(
        "MESSAGE_CREATE",
        json!({
            "id": "770033445566778804",
            "channel_id": DM_CH,
            "author": { "id": OWNER_USER_ID, "username": "owner", "bot": false },
            "content": "Replying to unknown message",
            "message_reference": { "channel_id": DM_CH, "message_id": "999999999999999999" }
        }),
    );
    let sent = h.dc.wait_sent_count(5).await;
    assert!(sent[4].content.contains("Reply directly to a specific CodeNomad message"));

    h.dc.push_dispatch(
        "MESSAGE_CREATE",
        json!({
            "id": "770033445566778805",
            "channel_id": DM_CH,
            "author": { "id": OWNER_USER_ID, "username": "owner", "bot": false },
            "content": "Replying across channels",
            "message_reference": { "channel_id": "888888888888888888", "message_id": sent[1].message_id }
        }),
    );
    let sent = h.dc.wait_sent_count(6).await;
    assert!(sent[5].content.contains("Reply directly to a specific CodeNomad message"));
    assert_eq!(
        h.oc.prompts.lock().unwrap().len(),
        prompts_before,
        "unknown or cross-channel message_reference must never prompt OpenCode"
    );

    stop.cancel();
    assert!(worker.await.unwrap());
}
