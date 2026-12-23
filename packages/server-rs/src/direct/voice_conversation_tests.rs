use super::{
    tests::fixture,
    voice::{self, DirectTool},
    voice_conversation::{ConversationTool, context},
};
use crate::{
    auth::Principal,
    speech::live::contract::{
        LiveVoiceClientMessage, LiveVoiceScope, LiveVoiceTool, read_client_message, read_live_voice_tool,
    },
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn a_request_reaches_the_open_or_named_conversation_and_never_a_refused_one() {
    let (app, fake, dir, server) = fixture().await;
    let principal = Principal(CancellationToken::new());
    let send = async |open: Option<&str>, session: &str| -> Value {
        let tool = ConversationTool::Send { session_id: session.into(), text: "Run the tests".into() };
        let open = open.map(str::to_owned);
        let output = voice::run(&app, &principal, None, open, DirectTool::Conversation(tool)).await;
        serde_json::from_str(&output).unwrap()
    };

    assert_eq!(send(Some("ses_orion_a"), "").await["sent"], true);
    assert_eq!(send(Some("ses_orion_a"), "ses_orion_b").await["sent"], true);
    {
        let prompts = fake.prompts.lock().unwrap();
        let sessions: Vec<_> = prompts.iter().map(|prompt| prompt.session_id.as_str()).collect();
        assert_eq!(sessions, ["ses_orion_a", "ses_orion_b"]);
        // A normal user message: the words alone, with no delivery mode while the agent rests.
        assert_eq!(prompts[0].body["text"], "Run the tests");
        assert!(prompts[0].body["id"].as_str().unwrap().starts_with("msg_"));
        assert!(prompts[0].body.get("delivery").is_none());
    }

    for (open, session) in
        [(None, ""), (Some("ses_orion_a"), "ses_unknown"), (None, "ses_cn_schedule_1"), (Some("ses_unknown"), "")]
    {
        assert!(send(open, session).await["error"].is_string(), "{open:?} {session}");
    }
    *fake.override_session_dir.lock().unwrap() = Some(dir.join("gone").to_string_lossy().into_owned());
    assert!(send(Some("ses_orion_a"), "").await["error"].is_string());
    *fake.override_session_dir.lock().unwrap() = None;
    // A sessionId that is not a string never falls back to the open conversation.
    for name in ["read_conversation", "send_to_conversation"] {
        for id in [json!(5), json!({ "id": "ses_orion_b" }), json!(true)] {
            let args = json!({ "sessionId": id, "text": "Run the tests" });
            let Some(LiveVoiceTool::Direct(tool)) = read_live_voice_tool(Some(&json!(name)), Some(&args)) else {
                panic!("{name} {args} ends the call");
            };
            let output = voice::run(&app, &principal, None, Some("ses_orion_a".into()), tool).await;
            assert!(output.contains("This conversation is not available"), "{name} {args}: {output}");
        }
    }
    // The model is told of an open conversation only once it passes the same check.
    let shown = context(&app, Some("ses_orion_a".into())).await;
    assert!(shown.contains(r#""sessionId":"ses_orion_a""#), "{shown}");
    for refused in [Some("ses_unknown".to_owned()), Some("ses_cn_schedule_1".to_owned()), None] {
        assert!(context(&app, refused).await.contains("No conversation is open"));
    }
    principal.0.cancel();
    assert!(send(Some("ses_orion_a"), "").await["error"].is_string());
    assert_eq!(fake.prompts.lock().unwrap().len(), 2);
    server.abort();
}

#[test]
fn only_an_application_that_follows_the_open_conversation_reaches_conversations() {
    let read = |value: Value| read_client_message(value.as_object().unwrap());
    let scope = |value: Value| match read(value) {
        Some(LiveVoiceClientMessage::Start { scope, .. }) => scope,
        other => panic!("not a start: {other:?}"),
    };
    let older = scope(json!({ "type": "start", "scope": "direct" }));
    assert_eq!(older, LiveVoiceScope::Direct(None));
    assert!(!older.tool_names().contains(&"send_to_conversation"));

    let none_open = scope(json!({ "type": "start", "scope": "direct", "conversation": null }));
    assert_eq!(none_open, LiveVoiceScope::Direct(Some(None)));
    assert!(none_open.tool_names().contains(&"send_to_conversation"));
    let resumed = scope(json!({ "type": "start", "scope": "direct", "conversation": "ses_a", "history": "hi" }));
    assert_eq!(resumed, LiveVoiceScope::Direct(Some(Some("ses_a".into()))));

    let switched = read(json!({ "type": "conversation", "sessionId": "ses_b" }));
    assert_eq!(switched, Some(LiveVoiceClientMessage::Conversation { session: Some("ses_b".into()) }));
    assert_eq!(read(json!({ "type": "conversation", "sessionId": "../ses" })), None);
    assert_eq!(read(json!({ "type": "start", "scope": "direct", "conversation": 1 })), None);
}
