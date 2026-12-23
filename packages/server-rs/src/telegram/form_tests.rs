use axum::http::{Method, StatusCode as Status};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{
    model, run,
    tests::{VALID_TOKEN, call_tg_route, setup},
};
use crate::{
    auth::Principal,
    direct::{
        form_fixture::{status, until},
        model::FormStatus,
    },
};

#[tokio::test]
async fn a_question_is_answered_from_telegram() {
    let h = setup("tg-forms").await;
    let stop = CancellationToken::new();
    let worker = tokio::spawn(run(h.app.clone(), stop.clone()));
    let config = json!({ "botToken": VALID_TOKEN, "enabled": true, "autoMirrorNewThreads": true });
    let principal = Principal(CancellationToken::new());
    let (st, _, _) = call_tg_route(&h.app, Method::PUT, "/api/telegram/config", principal, false, Some(config)).await;
    assert_eq!(st, Status::OK);
    let (challenge, _) = h.app.telegram.issue_pairing_code(model::now_ms()).unwrap();
    let chat = model::PairedChat {
        chat_id: 4242,
        chat_type: "private".into(),
        title: None,
        username: None,
        paired_by_user_id: 4242,
        paired_at: model::now_ms(),
    };
    let code = model::normalize_pairing_code(&challenge.code).unwrap();
    h.app.telegram.try_complete_pairing_at_epoch(None, &code, chat, model::now_ms()).unwrap();

    h.forms.ask(&h.app, "ses_tg_forms", "form_1");
    let first = h.tg.wait_sent_count(1).await[0].clone();
    assert!(first.text.contains("Which database?"));
    let (label, postgres) = first.inline_keyboard[1][0].clone();
    assert_eq!(label, "Postgres");
    assert!(postgres.len() <= 64);

    let press = |update: i64, user: i64| {
        h.tg.push_update(json!({
            "update_id": update,
            "callback_query": {
                "id": format!("cb_{update}"),
                "from": { "id": user, "is_bot": false },
                "message": { "message_id": first.message_id, "chat": { "id": 4242, "type": "private" } },
                "data": postgres
            }
        }));
    };
    let say = |update: i64, text: &str| {
        h.tg.push_update(json!({
            "update_id": update,
            "message": {
                "message_id": update + 1000,
                "from": { "id": 4242, "is_bot": false },
                "chat": { "id": 4242, "type": "private" },
                "text": text
            }
        }));
    };
    // Someone else in the chat can't answer.
    press(1, 666);
    press(2, 4242);
    let next = until("the second question", || h.forms.edits.lock().unwrap().first().cloned()).await;
    assert!(next["text"].as_str().unwrap().contains("Which port?"));

    say(3, "soon");
    assert!(h.tg.wait_sent_count(2).await[1].text.contains("number"));
    assert!(h.forms.answers.lock().unwrap().is_empty());
    say(4, "8080");
    let closed = until("the closed question", || h.forms.edits.lock().unwrap().get(1).cloned()).await;
    assert!(closed["text"].as_str().unwrap().contains("✓ Postgres\n✓ 8080"), "{closed}");
    assert_eq!(closed["reply_markup"]["inline_keyboard"], json!([]));
    assert_eq!(h.forms.answers.lock().unwrap().as_slice(), &[json!({ "db": "pg", "port": 8080 })]);
    assert_eq!(status(&h.app, "ses_tg_forms", "form_1"), Some(FormStatus::Answered));
    assert!(h.oc.prompts.lock().unwrap().is_empty(), "an answer never becomes a prompt");

    // Once nothing waits for text, a message goes to the agent again, even a path.
    say(5, "/var/log/app.log");
    h.oc.wait_prompt_count(1).await;

    // Answered in the conversation: the buttons disappear here.
    h.forms.ask(&h.app, "ses_tg_forms", "form_2");
    let again = h.tg.wait_sent_count(3).await[2].clone();
    until("the second card", || {
        let thread = h.app.direct.list_for_session("ses_tg_forms", None).unwrap().remove(0);
        h.app.telegram.mirrored_message(&thread.id, &thread.messages.last()?.id)
    })
    .await;
    h.forms.settle_elsewhere(&h.app, "form_2", &json!({ "db": "sqlite", "port": 1 }));
    let closed = until("the second closed card", || h.forms.edits.lock().unwrap().get(2).cloned()).await;
    assert_eq!(closed["message_id"], again.message_id);
    assert!(closed["text"].as_str().unwrap().contains("✓ SQLite"));

    stop.cancel();
    assert!(worker.await.unwrap());
}
