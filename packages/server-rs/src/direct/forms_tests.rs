use super::{
    form_chat::{self, Chat},
    forms,
    model::{DirectThread, FormStatus, MAX_STORE_BYTES},
    tests::{FakeOpenCodeState, call_route, fixture},
};
use crate::{Shared, auth::Principal, direct::voice::DirectTool, settings::Kind};
use axum::http::{Method, StatusCode as Status};
use serde_json::{Value, json};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

fn ask(fake: &FakeOpenCodeState, id: &str) -> Value {
    let row = json!({
        "id": id,
        "sessionID": "ses_orion_a",
        "title": "Question",
        "metadata": { "kind": "question" },
        "fields": [{
            "key": "q1", "type": "string", "description": "Quelle base ?",
            "options": [{ "value": "sqlite", "label": "SQLite" }, { "value": "pg", "label": "Postgres" }]
        }],
        "state": { "status": "pending" }
    });
    fake.forms.lock().unwrap().insert(id.to_owned(), row.clone());
    json!({ "type": "form.created", "data": { "form": row } })
}

fn observe(app: &Shared, event: &Value) {
    forms::observe(app, &app.native.endpoint().unwrap(), event);
}

async fn thread_where(app: &Shared, ready: impl Fn(&DirectThread) -> bool) -> DirectThread {
    for _ in 0..200 {
        if let Some(thread) = app.direct.list_for_session("ses_orion_a", None).unwrap().into_iter().find(&ready) {
            return thread;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("thread never reached the expected state");
}

fn status(thread: &DirectThread, form: &str) -> Option<FormStatus> {
    thread.messages.iter().filter_map(|m| m.form.as_ref()).find(|f| f.id == form).map(|f| f.status)
}

#[tokio::test]
async fn a_native_question_is_answered_once_under_its_own_form() {
    let (app, fake, _dir, server) = fixture().await;
    let created = ask(&fake, "form_1");
    observe(&app, &created);
    let thread = thread_where(&app, |t| status(t, "form_1") == Some(FormStatus::Pending)).await;
    assert!(thread.needs_reply);
    assert_eq!(thread.messages[0].text, "Quelle base ?\n• SQLite\n• Postgres");

    // A repeated event keeps one card, and an ordinary message never settles the question.
    observe(&app, &created);
    let principal = Principal(CancellationToken::new());
    let base = format!("/api/direct/threads/{}", thread.id);
    let message = json!({ "clientMessageId": "free-text", "text": "Postgres" });
    let (code, sent) =
        call_route(&app, Method::POST, &format!("{base}/replies"), principal.clone(), None, Some(message)).await;
    assert_eq!(code, Status::OK);
    assert_eq!(sent["thread"]["needsReply"], true);
    assert_eq!(app.direct.pending_forms().len(), 1);

    let reply = format!("{base}/forms/form_1/reply");
    let answer = json!({ "answer": { "q1": "pg" } });
    let (code, body) = call_route(&app, Method::POST, &reply, principal.clone(), None, Some(answer.clone())).await;
    assert_eq!(code, Status::OK, "{body}");
    assert_eq!(body["thread"]["needsReply"], false);
    assert_eq!(body["thread"]["messages"][0]["form"]["status"], "answered");
    assert_eq!(body["thread"]["messages"][0]["form"]["answer"], answer["answer"]);

    let (code, _) = call_route(&app, Method::POST, &reply, principal, None, Some(answer.clone())).await;
    assert_eq!(code, Status::CONFLICT);
    assert_eq!(fake.form_calls.lock().unwrap().as_slice(), &[(Method::POST, "form_1".to_owned(), answer)]);
    server.abort();
}

#[tokio::test]
async fn a_messenger_form_is_drawn_in_the_language_saved_in_the_app() {
    let (app, fake, _dir, server) = fixture().await;
    observe(&app, &ask(&fake, "form_language"));
    let thread = thread_where(&app, |t| status(t, "form_language") == Some(FormStatus::Pending)).await;
    let form = thread.messages[0].form.as_ref().unwrap();
    let chat = Chat { name: "telegram", text_limit: 4096 };
    for (locale, skip) in [("fr", "Passer"), ("unknown", "Skip")] {
        app.settings.patch(Kind::Config, "ui", &json!({ "settings": { "locale": locale } })).ok().unwrap();
        let screen = form_chat::screen(&app, chat, &thread, form);
        assert_eq!(screen.buttons.last().unwrap().label, skip);
    }
    server.abort();
}

#[tokio::test]
async fn an_oversized_answer_still_closes_the_card() {
    let (app, fake, _dir, server) = fixture().await;
    observe(&app, &ask(&fake, "form_big"));
    thread_where(&app, |t| status(t, "form_big") == Some(FormStatus::Pending)).await;
    let answer = json!({ "q1": "x".repeat(MAX_STORE_BYTES) });
    observe(&app, &json!({ "type": "form.replied", "data": { "id": "form_big", "answer": answer } }));
    let thread = thread_where(&app, |t| status(t, "form_big") == Some(FormStatus::Answered)).await;
    assert!(!thread.needs_reply);
    server.abort();
}

#[tokio::test]
async fn a_call_answers_a_question_form_under_its_own_id() {
    let (app, fake, _dir, server) = fixture().await;
    observe(&app, &ask(&fake, "form_voice"));
    let thread_id = thread_where(&app, |t| status(t, "form_voice") == Some(FormStatus::Pending)).await.id;
    let principal = Principal(CancellationToken::new());
    let run = async |tool| -> Value {
        serde_json::from_str(&super::voice::run(&app, &principal, None, None, tool).await).unwrap()
    };
    let read = run(DirectTool::Read { thread_id: thread_id.clone() }).await;
    let asked = &read["messages"][0]["questionForm"];
    assert_eq!((&asked["formId"], &asked["questions"][0]["key"]), (&json!("form_voice"), &json!("q1")));
    assert_eq!(asked["questions"][0]["options"][1], json!({ "label": "Postgres" }));

    let answer = async |value: &str| {
        let answers = json!([{ "key": "q1", "values": [value] }]);
        run(DirectTool::AnswerForm { thread_id: thread_id.clone(), form_id: "form_voice".into(), answers }).await
    };
    assert!(answer("Oracle").await["error"].is_string());
    assert_eq!(answer("Postgres").await, json!({ "sent": true }));
    assert!(answer("SQLite").await["error"].is_string());
    let sent = json!({ "answer": { "q1": "pg" } });
    assert_eq!(fake.form_calls.lock().unwrap().as_slice(), &[(Method::POST, "form_voice".to_owned(), sent)]);
    server.abort();
}

#[tokio::test]
async fn a_question_settled_elsewhere_closes_its_card() {
    let (app, fake, _dir, server) = fixture().await;
    // Answered in the conversation: the event closes the card.
    observe(&app, &ask(&fake, "form_event"));
    thread_where(&app, |t| status(t, "form_event") == Some(FormStatus::Pending)).await;
    observe(&app, &json!({ "type": "form.replied", "data": { "sessionID": "ses_orion_a", "id": "form_event" } }));
    let thread = thread_where(&app, |t| status(t, "form_event") == Some(FormStatus::Answered)).await;
    assert!(!thread.needs_reply);

    // The event was missed: answering reports the conflict and closes the card without a second reply.
    observe(&app, &ask(&fake, "form_missed"));
    thread_where(&app, |t| status(t, "form_missed") == Some(FormStatus::Pending)).await;
    fake.forms.lock().unwrap().get_mut("form_missed").unwrap()["state"] = json!({ "status": "cancelled" });
    let path = format!("/api/direct/threads/{}/forms/form_missed/reply", thread.id);
    let principal = Principal(CancellationToken::new());
    let (code, _) = call_route(&app, Method::POST, &path, principal.clone(), None, Some(json!({ "answer": {} }))).await;
    assert_eq!(code, Status::CONFLICT);
    thread_where(&app, |t| status(t, "form_missed") == Some(FormStatus::Cancelled)).await;

    // OpenCode restarted without the form: reconnecting closes the card.
    observe(&app, &ask(&fake, "form_lost"));
    thread_where(&app, |t| status(t, "form_lost") == Some(FormStatus::Pending)).await;
    fake.forms.lock().unwrap().remove("form_lost");
    forms::reconcile(app.clone(), app.native.endpoint().unwrap()).await;
    thread_where(&app, |t| status(t, "form_lost") == Some(FormStatus::Cancelled)).await;
    assert!(fake.form_calls.lock().unwrap().is_empty());

    // Dismissed from Direct.
    observe(&app, &ask(&fake, "form_dismissed"));
    thread_where(&app, |t| status(t, "form_dismissed") == Some(FormStatus::Pending)).await;
    let path = format!("/api/direct/threads/{}/forms/form_dismissed", thread.id);
    let (code, body) = call_route(&app, Method::DELETE, &path, principal, None, None).await;
    assert_eq!(code, Status::OK, "{body}");
    assert_eq!(body["thread"]["needsReply"], false);
    server.abort();
}
