use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

async fn send_raw_http(addr: SocketAddr, req: &str, half_close: bool) -> String {
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(req.as_bytes()).await.unwrap();
    if half_close {
        let _ = stream.shutdown().await;
    }
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut buf)).await;
    String::from_utf8_lossy(&buf).into_owned()
}

#[tokio::test]
async fn preview_and_prune_work_on_the_database_and_validate_inputs() {
    let h = Harness::new(true).await;
    let rev_a = rev('a');
    h.seed("ses a/b#c", &["m"]);
    h.seed("ses_single", &["other"]);

    // 1. Preview accepts IDs only and lists the technical parts.
    let target = json!({ "sessionID": "ses a/b#c", "messageID": "m" });
    let resp = h.client.post(h.url("/session-pruning/preview")).json(&target).send().await.unwrap();
    assert_eq!(resp.status(), Status::OK);
    let preview: Value = resp.json().await.unwrap();
    let parts: Vec<_> =
        preview["parts"].as_array().unwrap().iter().map(|p| (p["index"].as_u64(), &p["type"])).collect();
    assert_eq!(parts, [(Some(0), &json!("tool")), (Some(2), &json!("reasoning"))]);
    assert_eq!((&preview["status"], &preview["liveMutation"]), (&json!("preview"), &json!(true)));
    assert_eq!(h.mock.lock().unwrap().last_session_path.as_deref(), Some("/api/session/ses%20a%2Fb%23c"));

    // UTF-16 ID boundaries: 128 astral chars (256 UTF-16 code units) pass; 129 (258 units) -> 400.
    let astral = |count| "\u{1F600}".repeat(count);
    for (count, status) in [(128, Status::OK), (129, Status::BAD_REQUEST)] {
        let target = json!({ "sessionID": astral(count), "messageID": "m" });
        let r = h.client.post(h.url("/session-pruning/preview")).json(&target).send().await.unwrap();
        assert_eq!(r.status(), status);
    }

    // 2. A prune answers with its receipt, again on a retry, and tells the other servers.
    let revision = preview["revision"].as_str().unwrap();
    let prune = |revision: &str, indexes: &[u64]| {
        let body = json!({ "sessionID": "ses a/b#c", "messageID": "m", "revision": revision, "indexes": indexes });
        let request = h.client.post(h.url("/session-pruning/prune")).json(&body);
        async move { request.send().await.unwrap().json::<Value>().await.unwrap() }
    };
    let blocked = |reason: &str| json!({ "status": "blocked", "reason": reason });
    assert_eq!(prune(&rev_a, &[0]).await, blocked("conflict"));
    assert_eq!(prune(revision, &[1]).await, blocked("not_deletable"));
    h.database().execute("UPDATE session_v2 SET time_compacting=1", []).unwrap();
    assert_eq!(prune(revision, &[0, 2]).await, blocked("maintenance_required"));
    h.database().execute("UPDATE session_v2 SET time_compacting=NULL", []).unwrap();
    let done = prune(revision, &[0, 2]).await;
    assert_eq!(
        (&done["status"], &done["messageID"], &done["removedCount"]),
        (&json!("pruned"), &json!("m"), &json!(2))
    );
    let left = "SELECT data FROM session_message WHERE id='m'";
    let left: String = h.database().query_row(left, [], |row| row.get(0)).unwrap();
    assert!(left.contains("kept") && !left.contains("thought"), "{left}");
    assert_eq!(prune(revision, &[0, 2]).await, done);
    let told = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let told =
                h.mock.lock().unwrap().writes.iter().find(|(space, _)| space == "codenomad.session-pruning").cloned();
            if let Some((_, value)) = told {
                return serde_json::from_str::<Value>(&value).unwrap();
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(told["data"]["sessionID"], "ses a/b#c");
    assert_eq!(told["data"]["revision"], done["revision"]);

    // 3. Rejects caller-selected extra keys, bad revision/indexes, non-JSON types, empty/oversized bodies.
    h.mock.lock().unwrap().writes.clear();
    let before = h.stored();
    for bad in [
        json!({ "sessionID": "ses_single", "messageID": "m", "revision": rev_a, "indexes": [0], "location": { "directory": "/other" } }),
        json!({ "sessionID": "ses_single", "messageID": "m", "revision": rev_a, "indexes": [0], "rpcID": "other" }),
        json!({ "sessionID": "ses_single", "messageID": "m", "revision": rev_a, "indexes": [0], "databasePath": "live.db" }),
        json!({ "sessionID": "ses_single", "messageID": "m", "revision": rev_a, "indexes": [0], "content": [] }),
        json!({ "sessionID": "ses_single", "messageID": "m", "revision": "A".repeat(64), "indexes": [0] }),
        json!({ "sessionID": "ses_single", "messageID": "m", "revision": rev_a, "indexes": [] }),
        json!({ "sessionID": "ses_single", "messageID": "m", "revision": rev_a, "indexes": [0, 0] }),
        json!({ "sessionID": "ses_single", "messageID": "m", "revision": rev_a, "indexes": [-1] }),
        json!({ "sessionID": "ses_single", "messageID": "m", "revision": rev_a, "indexes": [100_001] }),
        json!({ "sessionID": "ses_single", "messageID": "m", "revision": rev_a, "indexes": [1.5] }),
    ] {
        let r = h.client.post(h.url("/session-pruning/prune")).json(&bad).send().await.unwrap();
        assert_eq!(r.status(), Status::BAD_REQUEST, "expected 400 for {bad}");
        assert_eq!(r.json::<Value>().await.unwrap(), json!({ "error": "Invalid pruning request" }));
    }

    let text_res = h
        .client
        .post(h.url("/session-pruning/preview"))
        .header(header::CONTENT_TYPE, "text/plain")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(text_res.status(), Status::BAD_REQUEST);

    let empty_json = h
        .client
        .post(h.url("/session-pruning/preview"))
        .header(header::CONTENT_TYPE, "application/json")
        .body("")
        .send()
        .await
        .unwrap();
    assert_eq!(empty_json.status(), Status::BAD_REQUEST);
    assert_eq!(empty_json.headers().get(header::CONNECTION).and_then(|v| v.to_str().ok()), Some("close"));
    assert_eq!(empty_json.json::<Value>().await.unwrap()["code"], "FST_ERR_CTP_EMPTY_JSON_BODY");

    let invalid_json = h
        .client
        .post(h.url("/session-pruning/preview"))
        .header(header::CONTENT_TYPE, "application/json")
        .body("{not-json")
        .send()
        .await
        .unwrap();
    assert_eq!(invalid_json.status(), Status::BAD_REQUEST);
    assert_eq!(invalid_json.headers().get(header::CONNECTION).and_then(|v| v.to_str().ok()), Some("close"));
    assert_eq!(invalid_json.json::<Value>().await.unwrap()["code"], "FST_ERR_CTP_INVALID_JSON_BODY");

    let bad_ct = h
        .client
        .post(h.url("/session-pruning/preview"))
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_ct.status(), Status::UNSUPPORTED_MEDIA_TYPE);

    let oversized = send_raw_http(
        h.server_addr,
        &format!(
            "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            h.path("/session-pruning/preview"),
            h.server_addr,
            1024 * 1024 + 16
        ),
        false,
    )
    .await;
    assert!(oversized.starts_with("HTTP/1.1 413 "), "got: {oversized}");
    assert!(oversized.to_ascii_lowercase().contains("\r\nconnection: close\r\n"), "got: {oversized}");
    assert!(oversized.contains("FST_ERR_CTP_BODY_TOO_LARGE"), "got: {oversized}");
    assert!(h.mock.lock().unwrap().proofs() == 0);
    assert_eq!(h.stored(), before);

    // Truncated body stream (EOF before Content-Length) must never be misclassified as 413.
    let truncated = send_raw_http(
        h.server_addr,
        &format!(
            "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: 64\r\n\r\n{{\"a\":",
            h.path("/session-pruning/preview"),
            h.server_addr
        ),
        true,
    )
    .await;
    assert!(!truncated.starts_with("HTTP/1.1 413 "), "truncated stream must not be 413, got: {truncated}");

    // Fastify HTTP edge parity:
    // - No Content-Type + Transfer-Encoding: chunked (empty body) -> 415.
    // - No Content-Type + Content-Length: 0 -> 400 Invalid pruning request.
    // - Local authenticated GET on pruning/history routes -> 404 (not 405).
    let chunked_empty = send_raw_http(
        h.server_addr,
        &format!(
            "POST {} HTTP/1.1\r\nHost: {}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n0\r\n\r\n",
            h.path("/session-pruning/preview"),
            h.server_addr
        ),
        false,
    )
    .await;
    assert!(chunked_empty.starts_with("HTTP/1.1 415 "), "got: {chunked_empty}");

    let no_ct_empty = send_raw_http(
        h.server_addr,
        &format!(
            "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            h.path("/session-pruning/preview"),
            h.server_addr
        ),
        false,
    )
    .await;
    assert!(no_ct_empty.starts_with("HTTP/1.1 400 "), "got: {no_ct_empty}");

    for suffix in ["/session-pruning/preview", "/session-pruning/prune", "/session-history/prune"] {
        let r = h.client.get(h.url(suffix)).send().await.unwrap();
        assert_eq!(r.status(), Status::NOT_FOUND, "local GET {suffix} must return 404");
        assert_eq!(r.json::<Value>().await.unwrap(), json!({ "message": "Not Found" }));
    }

    // 4. Another project than the folder's, or a session record that is not JSON, writes nothing.
    let payload = json!({ "sessionID": "ses_single", "messageID": "other", "revision": rev_a, "indexes": [0] });
    for (project, content_type, reason) in
        [("prj_2", "application/json", "not_deletable"), ("prj_1", "text/plain", "unavailable")]
    {
        {
            let mut g = h.mock.lock().unwrap();
            g.session_project = project.into();
            g.session_content_type = content_type.into();
        }
        let resp = h.client.post(h.url("/session-pruning/prune")).json(&payload).send().await.unwrap();
        assert_eq!(resp.json::<Value>().await.unwrap(), json!({ "status": "blocked", "reason": reason }));
    }
    assert_eq!(h.stored(), before);
}
