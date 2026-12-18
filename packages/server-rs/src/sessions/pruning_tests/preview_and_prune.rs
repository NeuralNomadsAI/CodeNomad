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
async fn preview_and_prune_pin_rpc_method_location_and_validate_inputs_and_outputs() {
    let h = Harness::new(true).await;
    let rev_a = rev('a');
    let rev_b = rev('b');

    // 1. Preview accepts IDs only, uses fixed "preview" method, strips extra part fields,
    //    exercises the real readiness nonce/ACK handshake, and accepts up to 100,001 parts.
    h.mock.lock().unwrap().rpc_output = Some(json!({
        "status": "preview",
        "revision": rev_a,
        "liveMutation": false,
        "parts": [{ "index": 0, "type": "tool", "bytes": 128, "extra": "dropped" }]
    }));
    let resp = h
        .client
        .post(h.url("/session-pruning/preview"))
        .json(&json!({ "sessionID": "ses a/b#c", "messageID": "m" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), Status::OK);
    assert_eq!(
        resp.json::<Value>().await.unwrap(),
        json!({
            "status": "preview",
            "revision": rev_a,
            "liveMutation": false,
            "parts": [{ "index": 0, "type": "tool", "bytes": 128 }]
        })
    );
    assert!(h.readiness_acks.load(Relaxed) >= 1, "real readiness nonce/ACK handshake must run");
    {
        let g = h.mock.lock().unwrap();
        assert_eq!(g.last_session_path.as_deref(), Some("/api/session/ses%20a%2Fb%23c"));
        assert_eq!(g.calls.len(), 1);
        assert_eq!(g.calls[0].method, "preview");
        assert_eq!(g.calls[0].directory, h.workspace_dir.to_string_lossy());
        assert_eq!(g.calls[0].input, json!({ "sessionID": "ses a/b#c", "messageID": "m" }));
    }

    // Large valid preview (100,001 parts, matching TS planner.ts max) must succeed.
    let large_parts: Vec<Value> = (0..100_001u64).map(|i| json!({ "index": i, "type": "tool", "bytes": 32 })).collect();
    h.mock.lock().unwrap().rpc_output = Some(json!({
        "status": "preview",
        "revision": rev_a,
        "liveMutation": false,
        "parts": large_parts,
    }));
    let big_resp = h
        .client
        .post(h.url("/session-pruning/preview"))
        .json(&json!({ "sessionID": "ses_single", "messageID": "m" }))
        .send()
        .await
        .unwrap();
    assert_eq!(big_resp.status(), Status::OK);
    let big_json: Value = big_resp.json().await.unwrap();
    assert_eq!(big_json["status"], "preview");
    assert_eq!(big_json["parts"].as_array().unwrap().len(), 100_001);

    // UTF-16 ID boundaries: 128 astral chars (256 UTF-16 code units) pass; 129 (258 units) -> 400.
    let astral_256 = "😀".repeat(128);
    let astral_258 = "😀".repeat(129);
    h.mock.lock().unwrap().rpc_output =
        Some(json!({ "status": "preview", "revision": rev_a, "liveMutation": false, "parts": [] }));
    let ok_u16 = h
        .client
        .post(h.url("/session-pruning/preview"))
        .json(&json!({ "sessionID": astral_256, "messageID": astral_256 }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_u16.status(), Status::OK);
    assert_eq!(ok_u16.json::<Value>().await.unwrap()["status"], "preview");
    let bad_u16 = h
        .client
        .post(h.url("/session-pruning/preview"))
        .json(&json!({ "sessionID": astral_258, "messageID": "m" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_u16.status(), Status::BAD_REQUEST);

    // 2. Prune forwards exact schema-checked body and returns pruned receipt or blocked reason.
    h.mock.lock().unwrap().calls.clear();
    h.mock.lock().unwrap().rpc_output = Some(json!({
        "status": "pruned",
        "messageID": "m",
        "revision": rev_b,
        "removedCount": 2
    }));
    let prune_payload = json!({ "sessionID": "ses_single", "messageID": "m", "revision": rev_a, "indexes": [0, 2] });
    let resp = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(resp.status(), Status::OK);
    assert_eq!(
        resp.json::<Value>().await.unwrap(),
        json!({ "status": "pruned", "messageID": "m", "revision": rev_b, "removedCount": 2 })
    );
    assert_eq!(h.mock.lock().unwrap().calls[0].method, "prune");

    for reason in ["conflict", "maintenance_required", "not_deletable", "unsupported_storage"] {
        h.mock.lock().unwrap().rpc_output = Some(json!({ "status": "blocked", "reason": reason }));
        let resp = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
        assert_eq!(resp.status(), Status::OK);
        assert_eq!(resp.json::<Value>().await.unwrap(), json!({ "status": "blocked", "reason": reason }));
    }

    // 3. Rejects caller-selected extra keys, bad revision/indexes, non-JSON types, empty/oversized bodies.
    h.mock.lock().unwrap().calls.clear();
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
    assert!(h.mock.lock().unwrap().calls.is_empty());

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

    // 4. Non-200 / non-JSON native RPC or session responses, malformed outputs, or mismatched
    //    receipts never report success.
    for (rpc_status, rpc_ct, output) in [
        (Status::INTERNAL_SERVER_ERROR, "application/json", json!({})),
        (
            Status::CREATED,
            "application/json",
            json!({ "status": "pruned", "messageID": "m", "revision": rev_a, "removedCount": 2 }),
        ),
        (
            Status::OK,
            "text/plain",
            json!({ "status": "pruned", "messageID": "m", "revision": rev_a, "removedCount": 2 }),
        ),
        (Status::OK, "application/json", json!({})),
        (Status::OK, "application/json", json!({ "status": "blocked", "reason": "unknown_reason" })),
        (
            Status::OK,
            "application/json",
            json!({ "status": "pruned", "messageID": "other", "revision": rev_a, "removedCount": 2 }),
        ),
        (
            Status::OK,
            "application/json",
            json!({ "status": "pruned", "messageID": "m", "revision": rev_a, "removedCount": 1 }),
        ),
        (
            Status::OK,
            "application/json",
            json!({ "status": "pruned", "messageID": "m", "revision": rev_a, "removedCount": 2, "extra": 1 }),
        ),
    ] {
        {
            let mut g = h.mock.lock().unwrap();
            g.rpc_status = rpc_status;
            g.rpc_content_type = rpc_ct.into();
            g.rpc_output = Some(output);
        }
        let resp = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
        assert_eq!(resp.status(), Status::OK);
        assert_eq!(resp.json::<Value>().await.unwrap(), json!({ "status": "blocked", "reason": "unavailable" }));
    }
    {
        let mut g = h.mock.lock().unwrap();
        g.rpc_status = Status::OK;
        g.rpc_content_type = "application/json".into();
        g.session_content_type = "text/plain".into();
        g.rpc_output = Some(json!({ "status": "pruned", "messageID": "m", "revision": rev_a, "removedCount": 2 }));
    }
    let bad_sess_ct = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(bad_sess_ct.json::<Value>().await.unwrap(), json!({ "status": "blocked", "reason": "unavailable" }));
}
