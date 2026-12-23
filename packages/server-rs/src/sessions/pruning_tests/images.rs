use super::*;

fn images_panel(digest: &str) -> Value {
    json!({
        "version": 1,
        "records": [{
            "manifest": {
                "id": "fixture.images", "name": "Fixture Images", "version": "1.0.0", "apiVersion": 1,
                "author": "Fixture", "license": "MIT", "repository": "https://github.com/fixture/images",
                "permissions": ["session.context", "images.conversation", "composer.prefill"]
            },
            "files": {"init.js": "module.exports = {};"},
            "digest": digest,
            "enabled": true
        }]
    })
}

/// A harness with the fixture panel script installed.
async fn with_panel() -> Harness {
    let h = Harness::new(true).await;
    fs::write(h.app.data.join("panel-scripts.json"), images_panel(&rev('a')).to_string()).unwrap();
    h
}

/// Calls a method of the fixture panel script and returns its answer.
async fn panel_call(h: &Harness, method: &str, session: Option<&str>, input: Value) -> Value {
    let digest = rev('a');
    let response = h
        .client
        .post(format!("{}/api/panel-scripts/fixture.images/call", h.base))
        .json(&json!({
            "instanceId": h.workspace_id, "digest": digest, "method": method, "sessionID": session, "input": input
        }))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body: Value = response.json().await.unwrap();
    assert_eq!(status, Status::OK, "{method}: {body}");
    body
}

#[tokio::test]
async fn composer_references_ask_once_per_target() {
    let h = with_panel().await;
    h.mock.lock().unwrap().rpc_output = Some(json!({"status":"path", "path":"reference.png"}));
    let targets = vec![json!({"messageID":"msg_image", "part":0}); 16];

    let result = panel_call(&h, "composer.references", Some("ses_image"), json!(targets)).await;
    assert_eq!(result["paths"], json!(vec!["reference.png"; 16]));
    assert_eq!(h.mock.lock().unwrap().calls.len(), 16);
}
