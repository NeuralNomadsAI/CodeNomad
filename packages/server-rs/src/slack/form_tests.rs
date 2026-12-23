use axum::http::{Method, StatusCode as Status};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{
    model, run,
    tests::{VALID_APP_TOKEN, VALID_BOT_TOKEN, call_slack_route, setup},
};
use crate::{
    auth::Principal,
    direct::{form_fixture::status, model::FormStatus},
};

const CHANNEL: &str = "D0FORMS01";
const USER: &str = "U0OWNER01";
const TEAM: &str = "T11111111";

#[tokio::test]
async fn a_question_is_answered_from_slack() {
    let h = setup("sl-forms").await;
    let stop = CancellationToken::new();
    let worker = tokio::spawn(run(h.app.clone(), stop.clone()));
    let config = json!({
        "botToken": VALID_BOT_TOKEN, "appToken": VALID_APP_TOKEN, "enabled": true, "autoMirrorNewThreads": true
    });
    let principal = Principal(CancellationToken::new());
    let (st, _, _) = call_slack_route(&h.app, Method::PUT, "/api/slack/config", principal, false, Some(config)).await;
    assert_eq!(st, Status::OK);
    h.sl.wait_ws_connections(1).await;
    let (challenge, _) = h.app.slack.issue_pairing_code(model::now_ms()).unwrap();
    let channel = model::PairedChannel {
        channel_id: CHANNEL.into(),
        team_id: TEAM.into(),
        team_name: None,
        paired_by_user_id: USER.into(),
        label: None,
        paired_at: model::now_ms(),
    };
    let code = model::normalize_pairing_code(&challenge.code).unwrap();
    h.app.slack.try_complete_pairing_at_epoch(None, &code, channel, model::now_ms()).unwrap();

    h.forms.ask(&h.app, "ses_sl_forms", "form_1");
    let first = h.sl.wait_sent_count(1).await[0].clone();
    assert!(first.text.contains("Which database?"));
    let (label, action_id, value) = first.buttons[1].clone();
    assert_eq!(label, "Postgres");

    h.sl.push_frame(json!({
        "envelope_id": "env_press",
        "type": "interactive",
        "payload": {
            "type": "block_actions",
            "team": { "id": TEAM },
            "user": { "id": USER },
            "channel": { "id": CHANNEL },
            "message": { "ts": first.ts, "text": first.text },
            "actions": [{ "action_id": action_id, "value": value }]
        }
    }));
    let next = h.sl.wait_updated_count(1).await[0].clone();
    assert_eq!(next.ts, first.ts);
    assert!(next.text.contains("Which port?"));

    h.sl.push_frame(json!({
        "envelope_id": "env_text",
        "type": "events_api",
        "payload": {
            "team_id": TEAM,
            "event": {
                "type": "message",
                "channel_type": "im",
                "channel": CHANNEL,
                "user": USER,
                "ts": "1700000501.000200",
                "text": "8080"
            }
        }
    }));
    let closed = h.sl.wait_updated_count(2).await[1].clone();
    assert!(closed.text.contains("✓ Postgres\n✓ 8080"), "{}", closed.text);
    assert!(closed.blocks.is_empty());
    assert_eq!(h.forms.answers.lock().unwrap().as_slice(), &[json!({ "db": "pg", "port": 8080 })]);
    assert_eq!(status(&h.app, "ses_sl_forms", "form_1"), Some(FormStatus::Answered));
    assert!(h.oc.prompts.lock().unwrap().is_empty(), "an answer never becomes a prompt");

    stop.cancel();
    assert!(worker.await.unwrap());
}
