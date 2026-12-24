use crate::worktrees::fence;

use super::*;

#[tokio::test]
async fn history_disconnect_cancels_both_upstream_reads_and_admits_the_next_session() {
    let h = Harness::new(true).await;
    let (started, finished) = {
        let mut mock = h.mock.lock().unwrap();
        mock.pause_rpc = true;
        (mock.rpc_started.clone(), mock.rpc_finished.clone())
    };
    for action in ["window", "outline"] {
        let start = |session: &str| {
            let client = h.client.clone();
            let url = h.url(&format!("/session-history/{action}"));
            let mut input = json!({"sessionID":session});
            if action == "window" {
                input["target"] = json!({"kind":"latest"});
            }
            tokio::spawn(async move { client.post(url).json(&input).send().await })
        };
        let stale = start("ses_old");
        tokio::time::timeout(Duration::from_secs(5), started.notified()).await.unwrap();
        stale.abort();
        let _ = stale.await;
        tokio::time::timeout(Duration::from_secs(2), finished.notified())
            .await
            .expect("client disconnect must drop the pending native RPC");
        let next = start("ses_new");
        tokio::time::timeout(Duration::from_secs(2), started.notified())
            .await
            .expect("the next session must obtain the released history capacity");
        next.abort();
        let _ = next.await;
        tokio::time::timeout(Duration::from_secs(2), finished.notified()).await.unwrap();
    }
}

#[tokio::test]
async fn batch_prune_route_validates_candidates_fences_carriers_and_receipts() {
    let h = Harness::new(true).await;
    let rev_a = rev('a');
    let batch_url = h.url("/session-history/prune");
    h.seed("ses_batch", &["m1", "m2"]);
    let revision = h.revision("ses_batch", "m1").await;
    let candidate = |message: &str, revision: &str| json!({ "messageID": message, "revision": revision, "toolCount": 1, "reasoningCount": 1 });
    let valid_batch =
        json!({ "sessionID": "ses_batch", "candidates": [candidate("m1", &revision), candidate("m2", &rev_a)] });

    // 1. A batch gives one result per message, in order.
    let ok = h.client.post(&batch_url).json(&valid_batch).send().await.unwrap();
    assert_eq!(ok.status(), Status::OK);
    let body = ok.json::<Value>().await.unwrap();
    assert_eq!(
        (&body["results"][0]["messageID"], &body["results"][0]["result"]["removedCount"]),
        (&json!("m1"), &json!(2))
    );
    assert_eq!(
        body["results"][1],
        json!({ "messageID": "m2", "result": { "status": "blocked", "reason": "conflict" } })
    );
    // 2. Rejects invalid batch bodies (0 or >512 candidates, duplicates, extra fields, >256 KiB).
    h.mock.lock().unwrap().writes.clear();
    let too_many: Vec<Value> = (0..513)
        .map(|i| json!({ "messageID": format!("m{i}"), "revision": rev_a, "toolCount": 1, "reasoningCount": 0 }))
        .collect();
    for bad in [
        json!({ "sessionID": "ses_batch", "candidates": [] }),
        json!({ "sessionID": "ses_batch", "candidates": too_many }),
        json!({
            "sessionID": "ses_batch",
            "candidates": [
                { "messageID": "m1", "revision": rev_a, "toolCount": 1, "reasoningCount": 0 },
                { "messageID": "m1", "revision": rev_a, "toolCount": 1, "reasoningCount": 0 },
            ]
        }),
        json!({ "sessionID": "ses_batch", "candidates": [{ "messageID": "m1", "revision": rev_a, "toolCount": 1, "reasoningCount": 0, "extra": true }] }),
    ] {
        let r = h.client.post(&batch_url).json(&bad).send().await.unwrap();
        assert_eq!(r.status(), Status::BAD_REQUEST);
        assert_eq!(r.json::<Value>().await.unwrap(), json!({ "error": "Invalid pruning batch" }));
    }
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let parsed = reqwest::Url::parse(&batch_url).unwrap();
        let mut stream =
            tokio::net::TcpStream::connect((parsed.host_str().unwrap(), parsed.port().unwrap())).await.unwrap();
        let req = format!(
            "POST {} HTTP/1.1\r\nHost: {}:{}\r\nContent-Type: application/json\r\nContent-Length: 262145\r\nConnection: close\r\n\r\n",
            parsed.path(),
            parsed.host_str().unwrap(),
            parsed.port().unwrap(),
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut resp = Vec::new();
        let _ = stream.read_to_end(&mut resp).await;
        let head = String::from_utf8_lossy(&resp);
        assert!(head.starts_with("HTTP/1.1 413 "), "expected 413, got: {head}");
    }
    assert!(h.mock.lock().unwrap().proofs() == 0);

    // 2b. A large batch is one request.
    let names: Vec<String> = (0..25).map(|i| format!("b{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    h.seed("ses_batch", &names);
    let batch_25: Vec<Value> = names.iter().map(|name| candidate(name, &revision)).collect();
    let large = json!({ "sessionID": "ses_batch", "candidates": batch_25 });
    let single = h.client.post(&batch_url).json(&large).send().await.unwrap();
    assert_eq!(single.status(), Status::OK);
    let results = single.json::<Value>().await.unwrap();
    let results = results["results"].as_array().unwrap();
    assert_eq!(results.len(), 25);
    assert!(results.iter().all(|entry| entry["result"]["status"] == "pruned"), "{results:?}");
    // Batch route checks ownership before readLocationRef: workspaceID: null / NUL -> 403, location: null -> 200 blocked.
    for ws_val in [Value::Null, json!("bad\0id")] {
        h.mock.lock().unwrap().session_workspace_id = Some(ws_val);
        let r = h.client.post(&batch_url).json(&valid_batch).send().await.unwrap();
        assert_eq!(r.status(), Status::FORBIDDEN);
        assert_eq!(r.json::<Value>().await.unwrap(), json!({ "error": "Session does not belong to workspace" }));
    }
    {
        let mut g = h.mock.lock().unwrap();
        g.session_workspace_id = None;
        g.session_location_null = true;
    }
    let null_loc = h.client.post(&batch_url).json(&valid_batch).send().await.unwrap();
    assert_eq!(null_loc.status(), Status::OK);
    assert_eq!(null_loc.json::<Value>().await.unwrap()["results"][0]["result"]["reason"], "unavailable");
    h.mock.lock().unwrap().session_location_null = false;

    // 4. Schedule carrier refuses batch before RPC; deletion fence returns 409.
    {
        let mut g = h.mock.lock().unwrap();
        g.writes.clear();
        g.session_title = "Mission schedule carrier".into();
    }
    let carrier_resp = h.client.post(&batch_url).json(&valid_batch).send().await.unwrap();
    assert_eq!(carrier_resp.status(), Status::OK);
    assert_eq!(carrier_resp.json::<Value>().await.unwrap()["results"][0]["result"]["reason"], "unavailable");
    assert!(h.mock.lock().unwrap().proofs() == 0);
    h.mock.lock().unwrap().session_title = "Ordinary".into();

    let ws_fence = fence::identity(&h.workspace_dir);
    let _blocked = fence::block(&[ws_fence]).await.unwrap();
    let fenced = h.client.post(&batch_url).json(&valid_batch).send().await.unwrap();
    assert_eq!(fenced.status(), Status::CONFLICT);
    assert_eq!(fenced.json::<Value>().await.unwrap(), json!({ "error": "Worktree deletion is in progress" }));
}
