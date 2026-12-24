//! What a fork reads instead of paging through the messages.
use super::*;

const MESSAGES: i64 = 95_000;

fn seed_long(conn: &Connection, root_str: &str) {
    seed_default(conn, root_str);
    conn.execute(
        "WITH RECURSIVE n(i) AS (VALUES(3) UNION ALL SELECT i+1 FROM n WHERE i<?1) \
         INSERT INTO session_message SELECT 'm'||i, 'ses_1', 'user', i, i, i, '{}' FROM n",
        [MESSAGES],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_message VALUES('live','ses_1','assistant',?1,1,1,'{\"time\":{\"created\":1}}')",
        [MESSAGES + 1],
    )
    .unwrap();
}

#[tokio::test]
async fn the_message_after_a_far_one_is_read_from_the_database() {
    let h = RouteHarness::start("fork-boundary", seed_long, vec![SessionReply { updated: 200, revert: None }]).await;
    let ask = async |body: Value| -> Value {
        h.client.post(format!("{}/fork", h.base)).json(&body).send().await.unwrap().json().await.unwrap()
    };
    let last = format!("m{MESSAGES}");
    for (message, expected) in [
        ("m2", json!({ "status": "found", "next": "m3" })),
        (last.as_str(), json!({ "status": "found", "next": "live" })),
        ("live", json!({ "status": "unfinished" })),
        ("absent", json!({ "status": "missing" })),
    ] {
        let mut answer = ask(json!({ "sessionID": "ses_1", "messageID": message })).await;
        // OpenCode's clock: what tells the copy asked for next from an older one.
        assert!(answer.as_object_mut().unwrap().remove("time").unwrap().as_u64() > Some(0));
        assert_eq!(answer, expected, "{message}");
    }
    assert_eq!(ask(json!({ "sessionID": "ses_1" })).await, json!({ "forking": false }));
    let proxy = h.app.any_workspace().unwrap().proxy_path;
    let mut fork =
        axum::http::Request::post(format!("{proxy}/api/session/ses_1/fork")).body(axum::body::Body::empty()).unwrap();
    fork.extensions_mut().insert(crate::auth_types::Principal(CancellationToken::new()));
    let copying = tokio::spawn(crate::opencode_proxy::relay(State(h.app.clone()), fork));
    tokio::time::timeout(Duration::from_secs(10), h.state.creating.notified()).await.unwrap();
    assert_eq!(ask(json!({ "sessionID": "ses_1" })).await, json!({ "forking": true }));
    copying.abort();
}
