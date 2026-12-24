use axum::http::{Method, StatusCode as Status};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{
    model, run,
    tests::{VALID_TOKEN, call_dc_route, setup},
};
use crate::{
    auth::Principal,
    direct::{
        form_fixture::{status, until},
        model::FormStatus,
    },
};

const CHANNEL: &str = "900100200300400501";
const USER: &str = "500100200300400501";

#[tokio::test]
async fn a_question_is_answered_from_discord() {
    let h = setup("dc-forms").await;
    let stop = CancellationToken::new();
    let worker = tokio::spawn(run(h.app.clone(), stop.clone()));
    let config = json!({ "botToken": VALID_TOKEN, "enabled": true, "autoMirrorNewThreads": true });
    let principal = Principal(CancellationToken::new());
    let (st, _, _) = call_dc_route(&h.app, Method::PUT, "/api/discord/config", principal, false, Some(config)).await;
    assert_eq!(st, Status::OK);
    h.dc.wait_ready_count(1).await;
    let (challenge, _) = h.app.discord.issue_pairing_code(model::now_ms()).unwrap();
    let channel = model::PairedChannel {
        channel_id: CHANNEL.into(),
        channel_type: "dm".into(),
        guild_id: None,
        name: None,
        paired_by_user_id: USER.into(),
        paired_by_username: None,
        paired_at: model::now_ms(),
    };
    let code = model::normalize_pairing_code(&challenge.code).unwrap();
    h.app.discord.try_complete_pairing_at_epoch(None, &code, channel, model::now_ms()).unwrap();

    h.forms.ask(&h.app, "ses_dc_forms", "form_1");
    let first = h.dc.wait_sent_count(1).await[0].clone();
    assert!(first.content.contains("Which database?"));
    let (label, postgres) = first.buttons[1].clone();
    assert_eq!(label, "Postgres");

    h.dc.push_dispatch(
        "INTERACTION_CREATE",
        json!({
            "id": "990011223344556601",
            "token": "synth_inter_token_1",
            "type": 3,
            "channel_id": CHANNEL,
            "user": { "id": USER, "username": "owner", "bot": false },
            "message": { "id": first.message_id, "channel_id": CHANNEL },
            "data": { "custom_id": postgres, "component_type": 2 }
        }),
    );
    let next = until("the second question", || h.forms.edits.lock().unwrap().first().cloned()).await;
    assert!(next["content"].as_str().unwrap().contains("Which port?"));
    assert_eq!(h.dc.wait_interaction_cb_count(1).await[0].kind, 6);

    h.dc.push_dispatch(
        "MESSAGE_CREATE",
        json!({
            "id": "770011223344556601",
            "channel_id": CHANNEL,
            "author": { "id": USER, "username": "owner", "bot": false },
            "content": "8080"
        }),
    );
    let closed = until("the closed question", || h.forms.edits.lock().unwrap().get(1).cloned()).await;
    assert!(closed["content"].as_str().unwrap().contains("✓ Postgres\n✓ 8080"), "{closed}");
    assert_eq!(closed["components"], json!([]));
    assert_eq!(h.forms.answers.lock().unwrap().as_slice(), &[json!({ "db": "pg", "port": 8080 })]);
    assert_eq!(status(&h.app, "ses_dc_forms", "form_1"), Some(FormStatus::Answered));
    assert!(h.oc.prompts.lock().unwrap().is_empty(), "an answer never becomes a prompt");

    stop.cancel();
    assert!(worker.await.unwrap());
}
