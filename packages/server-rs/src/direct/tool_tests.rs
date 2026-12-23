//! `codenomad.direct` as this server gives it, without the plugin.
use super::tests::fixture;
use super::tool_call;
use serde_json::{Value, json};
use std::future::ready;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn the_tool_publishes_once_and_only_into_the_callers_threads() {
    let (app, _, _, server) = fixture().await;
    let call = |session: &'static str, input: Value| {
        let app = app.clone();
        async move { tool_call(&app, session, &input, CancellationToken::new(), ready(true)).await }
    };
    let publish = json!({ "action": "publish", "text": "Ready?", "clientMessageId": "one" });
    let first: Value = serde_json::from_str(&call("ses_orion_a", publish.clone()).await.unwrap()).unwrap();
    let again: Value = serde_json::from_str(&call("ses_orion_a", publish).await.unwrap()).unwrap();
    assert_eq!(again["deduplicated"], true);
    assert_eq!(first["message"]["id"], again["message"]["id"]);

    let thread = &first["thread"]["id"];
    for input in [
        json!({ "action": "read", "threadId": thread }),
        json!({ "action": "publish", "text": "Hijack", "threadId": thread }),
    ] {
        let refused = call("ses_orion_b", input).await.unwrap_err();
        assert!(refused.starts_with("Direct channel unavailable: "), "{refused}");
    }
    let extra = json!({ "action": "read", "text": "x" });
    for input in [extra, json!({ "action": "publish", "text": "x", "title": null })] {
        let refused = call("ses_orion_a", input).await.unwrap_err();
        assert!(refused.starts_with("Invalid direct message input."), "{refused}");
    }
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let late = json!({ "action": "publish", "text": "Late" });
    assert!(tool_call(&app, "ses_orion_a", &late, cancelled, ready(true)).await.is_err());

    let read: Value = serde_json::from_str(&call("ses_orion_a", json!({ "action": "read" })).await.unwrap()).unwrap();
    assert_eq!(read["threads"].as_array().unwrap().len(), 1);
    assert_eq!(read["threads"][0]["messages"].as_array().unwrap().len(), 1);
    server.abort();
}
