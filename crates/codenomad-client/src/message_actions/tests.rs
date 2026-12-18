use super::{
    Backend, CleanupOutcome, CleanupSelection, SessionPruneCandidate,
    session_ops::verified_user_text,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[test]
fn user_text_refuses_another_prompt_or_a_changed_suffix() {
    let expected = Sha256::digest(b"prefix:original").into();
    let row = json!({"id":"m","type":"user","sessionID":"s","text":"prefix:original"});
    let read = |value| verified_user_text(value, "s", "m", expected);
    assert_eq!(read(row.clone()).unwrap(), "prefix:original");
    for invalid in [
        Value::Null,
        json!({"data":null}),
        json!({"data":[]}),
        json!({"data":1}),
    ] {
        assert!(read(invalid).is_err());
    }
    for (key, value) in [
        ("id", "other"),
        ("sessionID", "other"),
        ("type", "assistant"),
        ("text", "prefix:"),
        ("text", "prefix:modified"),
    ] {
        let mut changed = row.clone();
        changed[key] = json!(value);
        assert!(read(json!({"data":changed})).is_err());
    }
}

fn candidates(count: usize) -> Vec<SessionPruneCandidate> {
    let rev = "a".repeat(64);
    (0..count)
        .map(|i| SessionPruneCandidate {
            message_id: format!("m-{i}"),
            revision: rev.clone(),
            tool_count: 1,
            reasoning_count: 1,
        })
        .collect()
}

async fn read_request_json(stream: &mut tokio::net::TcpStream) -> Value {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut tmp).await.unwrap();
        assert!(n > 0);
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let headers = std::str::from_utf8(&buf[..header_end]).unwrap();
    let content_length = headers
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0);
    while buf.len() < header_end + content_length {
        let n = stream.read(&mut tmp).await.unwrap();
        assert!(n > 0);
        buf.extend_from_slice(&tmp[..n]);
    }
    serde_json::from_slice(&buf[header_end..header_end + content_length]).unwrap()
}

async fn write_json(stream: &mut tokio::net::TcpStream, status: u16, body: &Value) {
    let bytes = serde_json::to_vec(body).unwrap();
    let head = format!(
        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(&bytes).await.unwrap();
}

#[test]
fn session_prune_includes_candidates_beyond_512_pages() {
    let route = "POST /api/workspaces/workspace/session-history/query HTTP/1.1";
    let mut request = json!({
        "sessionID":"session", "query":"", "includeTechnical":true, "purpose":"prune"
    });
    let mut steps = Vec::new();
    for page in 0..=512 {
        let next = (page < 512).then(|| format!("cursor-{}", page + 1));
        let reply = json!({
            "status":"page", "scanned":32, "skipped":1, "cursor":next,
            "candidates":[{"messageID":format!("m-{page}"), "revision":"a".repeat(64),
                "toolCount":1, "reasoningCount":1}]
        });
        steps.push((route, Some(request.clone()), reply, false));
        request["cursor"] = json!(next);
    }
    crate::timeline::tests::http_probe(steps, async |backend, _| {
        let plan = backend.plan_session_prune().await.unwrap();
        assert_eq!(plan.candidates, candidates(513));
        assert_eq!(
            (plan.tool_count, plan.reasoning_count, plan.skipped),
            (513, 513, 513)
        );
    });
}

#[test]
fn cleanup_keeps_confirmed_prunes_when_the_next_batch_is_unauthorized() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            assert_eq!(read_request_json(&mut stream).await["scope"], "older");
            write_json(&mut stream, 404, &Value::Null).await;

            let (mut stream, _) = listener.accept().await.unwrap();
            assert_eq!(read_request_json(&mut stream).await["purpose"], "prune");
            let rows: Vec<_> = (0..513)
                .map(|i| {
                    json!({"messageID":format!("m-{i}"), "revision":"a".repeat(64),
                    "toolCount":1, "reasoningCount":0})
                })
                .collect();
            let page = json!({"status":"page","cursor":null,"candidates":rows});
            write_json(&mut stream, 200, &page).await;

            let (mut stream, _) = listener.accept().await.unwrap();
            let first = read_request_json(&mut stream).await;
            assert_eq!(first["only"], "tool");
            assert_eq!(first["candidates"], json!(&rows[..512]));
            let results: Vec<_> = rows[..512]
                .iter()
                .map(|row| {
                    let id = &row["messageID"];
                    json!({"messageID":id,"result":{"status":"pruned","messageID":id,
                    "removedCount":1,"revision":"b".repeat(64)}})
                })
                .collect();
            write_json(&mut stream, 200, &json!({"results":results})).await;

            let (mut stream, _) = listener.accept().await.unwrap();
            let last = read_request_json(&mut stream).await;
            assert_eq!(last["only"], "tool");
            assert_eq!(last["candidates"], json!(&rows[512..]));
            write_json(&mut stream, 401, &Value::Null).await;
        });
        let mut backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        backend.workspace = "workspace".into();
        backend.session = "session".into();
        let plan = backend.preview_cleanup().await.unwrap();
        let choice = CleanupSelection {
            reasoning: false,
            ..Default::default()
        };
        let outcome = backend.apply_cleanup(plan, choice).await;
        server.await.unwrap();
        assert!(crate::http::is_unauthorized(
            outcome.error.as_ref().unwrap()
        ));
        assert_eq!((outcome.pruned, outcome.failed), (512, 0));
    });
}

#[test]
fn execute_session_prune_sends_single_batch_and_falls_back_on_legacy_cap() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        // 1. Single request for 25 candidates.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_request_json(&mut stream).await;
            let items = req["candidates"].as_array().unwrap();
            assert_eq!(items.len(), 25);
            let results: Vec<Value> = items
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    if i == 5 {
                        json!({ "messageID": c["messageID"], "result": { "status": "blocked", "reason": "conflict" } })
                    } else {
                        json!({ "messageID": c["messageID"], "result": { "status": "pruned", "messageID": c["messageID"], "revision": "b".repeat(64), "removedCount": 2 } })
                    }
                })
                .collect();
            write_json(&mut stream, 200, &json!({ "results": results })).await;
        });
        let mut backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        backend.workspace = "ws_1".into();
        backend.session = "ses_1".into();
        let mut outcome = CleanupOutcome::default();
        backend
            .execute_session_prune(&candidates(25), None, &mut outcome)
            .await
            .unwrap();
        assert_eq!((outcome.pruned, outcome.failed), (24, 1));
        server.await.unwrap();

        // 2. Legacy server rejecting >16 candidates with 413 falls back to 16-candidate chunks.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut seen = Vec::new();
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let req = read_request_json(&mut stream).await;
                let items = req["candidates"].as_array().unwrap();
                seen.push(items.len());
                if items.len() > 16 {
                    write_json(&mut stream, 413, &json!({ "error": "too large" })).await;
                } else {
                    let results: Vec<Value> = items
                        .iter()
                        .map(|c| {
                            json!({ "messageID": c["messageID"], "result": { "status": "pruned", "messageID": c["messageID"], "revision": "b".repeat(64), "removedCount": 2 } })
                        })
                        .collect();
                    write_json(&mut stream, 200, &json!({ "results": results })).await;
                }
            }
            seen
        });
        let mut backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        backend.workspace = "ws_1".into();
        backend.session = "ses_1".into();
        let mut outcome = CleanupOutcome::default();
        backend
            .execute_session_prune(&candidates(25), None, &mut outcome)
            .await
            .unwrap();
        assert_eq!((outcome.pruned, outcome.failed), (25, 0));
        assert_eq!(server.await.unwrap(), vec![25, 16, 9]);
    });
}
