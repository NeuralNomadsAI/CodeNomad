use super::{bridge, tests::fixture, voice};
use crate::{auth::Principal, direct::voice::DirectTool};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn a_call_reads_a_thread_and_answers_its_open_question_once_asked() {
    let (app, fake, _dir, server) = fixture().await;
    let long = format!("Quelle base ? {}", "é\"".repeat(1_900));
    for (kind, text) in [("info", "Bonjour"), ("question", long.as_str())] {
        let message = json!({ "title": "Base", "label": "Orion", "kind": kind, "text": text });
        let _ = bridge(&app, "direct-publish", "ses_orion_a", Some(message)).await.unwrap();
    }
    let principal = Principal(CancellationToken::new());
    let run = async |tool| -> Value {
        let output = voice::run(&app, &principal, Some("device-1".into()), None, tool).await;
        assert!(output.len() < 14 * 1024);
        serde_json::from_str(&output).unwrap()
    };

    let listed = run(DirectTool::List).await;
    assert_eq!(listed["total"], 1);
    let row = &listed["threads"][0];
    assert_eq!((&row["agent"], &row["unread"], &row["waitingForReply"]), (&json!("Orion"), &json!(2), &json!(true)));
    let thread_id = row["threadId"].as_str().unwrap().to_owned();

    let read = run(DirectTool::Read { thread_id: thread_id.clone() }).await;
    assert_eq!(read["messages"][0]["text"], "Bonjour");
    assert_eq!(read["messages"].as_array().unwrap().len(), 2);
    let thread = app.direct.get_thread(&thread_id).unwrap();
    assert_eq!((thread.unread_count, thread.needs_reply), (0, true));

    let wrong = run(DirectTool::Reply { thread_id: "dth_other".into(), text: "SQLite".into() }).await;
    let empty = run(DirectTool::Reply { thread_id: thread_id.clone(), text: String::new() }).await;
    assert!(wrong["error"].is_string() && empty["error"].is_string());
    assert!(fake.prompts.lock().unwrap().is_empty());

    let sent = run(DirectTool::Reply { thread_id: thread_id.clone(), text: "SQLite".into() }).await;
    assert_eq!(sent, json!({ "sent": true }));
    let thread = app.direct.get_thread(&thread_id).unwrap();
    let reply = thread.messages.last().unwrap();
    assert_eq!(reply.in_reply_to.as_deref(), Some(thread.messages[1].id.as_str()));
    assert_eq!(reply.device_id.as_deref(), Some("device-1"));
    assert!(!thread.needs_reply);
    assert_eq!(fake.prompts.lock().unwrap().len(), 1);

    principal.0.cancel();
    let refused = run(DirectTool::Reply { thread_id, text: "Postgres".into() }).await;
    assert!(refused["error"].is_string());
    assert_eq!(fake.prompts.lock().unwrap().len(), 1);
    server.abort();
}
