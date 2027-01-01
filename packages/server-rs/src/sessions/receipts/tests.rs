use super::*;
use axum::{Router, routing::get};
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

async fn receipt_test_app(
    base: &FsPath,
    ws_dir: &FsPath,
    cfg_dir: &FsPath,
) -> (Shared, Workspace, tokio::task::JoinHandle<()>) {
    let cfg_str = cfg_dir.to_string_lossy().into_owned();
    let ws_str = ws_dir.to_string_lossy().into_owned();
    let router = Router::new()
        .route(
            "/api/config",
            get({
                let cfg_str = cfg_str.clone();
                move || {
                    let cfg_str = cfg_str.clone();
                    async move { Json(json!([{"type": "directory", "path": cfg_str}])) }
                }
            }),
        )
        .route(
            "/api/session/{session}",
            get({
                let ws_str = ws_str.clone();
                move |Path(session): Path<String>| {
                    let ws_str = ws_str.clone();
                    async move {
                        Json(json!({
                            "data": {
                                "id": session,
                                "projectID": "proj_receipt",
                                "location": { "directory": ws_str }
                            }
                        }))
                    }
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "opencode".into(),
        password: None,
        file: None,
        cookie: "cn".into(),
        token: false,
        skip: true,
        managed_local: false,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        base.join("config.yaml").to_str().unwrap(),
    ));
    let app = Arc::new(App::new(
        auth,
        0,
        base.to_path_buf(),
        base.to_path_buf(),
        false,
        settings,
        Value::Null,
        crate::opencode::Native::test_connection(addr),
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    let ws = make_workspace(ws_dir);
    app.inner.lock().unwrap().workspaces.push(ws.clone());
    (app, ws, server)
}

fn make_workspace(ws_dir: &FsPath) -> Workspace {
    let wid = Uuid::new_v4();
    let dir_str = ws_dir.to_string_lossy().into_owned();
    Workspace {
        id: wid,
        request_id: None,
        path: ws_dir.to_path_buf(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{wid}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({ "directory": dir_str }),
        temporary: None,
    }
}

fn drain(app: &App, sub: &crate::events::Sub) -> Vec<Value> {
    let mut out = Vec::new();
    while let crate::events::Next::Frame(text) = app.events.pop(sub) {
        out.push(serde_json::from_str(&text).unwrap());
    }
    out
}

#[tokio::test]
async fn capture_enriches_incomplete_codenomad_receipt_from_compact_denial_and_notifies() {
    let base = dunce::canonicalize(crate::shared::test_dir("receipt-compact-denial")).unwrap();
    let ws_dir = base.join("repo");
    let cfg_dir = base.join("cfg");
    std::fs::create_dir_all(&ws_dir).unwrap();
    std::fs::create_dir_all(&cfg_dir).unwrap();
    let (app, ws, server) = receipt_test_app(&base, &ws_dir, &cfg_dir).await;
    let endpoint = app.native.endpoint().unwrap();
    let sub = app.events.subscribe();

    // Simulate compact denial::decode stopping at "metadata" before "source" and "message".
    let compact_request = json!({
        "id": "perm_compact_1",
        "sessionID": "ses_compact_1",
        "action": "edit",
        "resources": ["src/lib.rs"]
    });
    let input = json!({ "decision": "reject", "message": "not now" });
    let prepared = prepare(&app, &endpoint, &compact_request, &input, &ProofReadBudget::new()).await.unwrap();
    let file = prepared.file.clone();
    let ws_str = ws_dir.to_string_lossy().into_owned();
    prepared.confirm(&app, &endpoint, &ws, &ws_str).await.unwrap();

    let before = read(&file).unwrap().unwrap();
    let before_receipt = before.receipt.as_ref().unwrap();
    assert_eq!(before_receipt.origin, "codenomad");
    assert_eq!(before_receipt.decision, "reject");
    assert_eq!(before_receipt.reason.as_deref(), Some("not now"));
    assert!(before_receipt.request.source.is_none());
    let resolved_at = before_receipt.resolved_at;
    let _ = drain(&app, &sub);

    // Late permission.asked arrives with the full snapshot including source and message.
    let asked = json!({
        "type": "permission.asked",
        "data": {
            "id": "perm_compact_1",
            "sessionID": "ses_compact_1",
            "action": "edit",
            "message": "Edit lib.rs",
            "resources": ["src/lib.rs"],
            "source": { "type": "tool", "messageID": "msg_anchor_1", "id": "call_1" }
        }
    });
    observe(&app, &endpoint, &asked, std::slice::from_ref(&ws), Some(&ws_str)).await.unwrap();

    let after = read(&file).unwrap().unwrap();
    let after_receipt = after.receipt.as_ref().unwrap();
    assert_eq!(after.request.source.as_ref().map(|s| s.message_id.as_str()), Some("msg_anchor_1"));
    assert_eq!(after_receipt.request.source.as_ref().map(|s| s.message_id.as_str()), Some("msg_anchor_1"));
    assert_eq!(after_receipt.request.request_message.as_deref(), Some("Edit lib.rs"));
    assert_eq!(after_receipt.origin, "codenomad");
    assert_eq!(after_receipt.decision, "reject");
    assert_eq!(after_receipt.reason.as_deref(), Some("not now"));
    assert_eq!(after_receipt.resolved_at, resolved_at);

    let events = drain(&app, &sub);
    assert!(
        events.iter().any(|e| e["type"] == "permission.receiptsChanged"
            && e["instanceId"] == ws.id.to_string()
            && e.get("messageId").is_none()),
        "expected unanchored invalidation: {events:?}"
    );
    assert!(
        events.iter().any(|e| {
            e["type"] == "permission.receiptsChanged"
                && e["instanceId"] == ws.id.to_string()
                && e["messageId"] == "msg_anchor_1"
        }),
        "expected anchored messageId invalidation: {events:?}"
    );

    // A yolo receipt must stay untouched.
    let yolo_scope = scope(&app, &endpoint, &ProofReadBudget::new()).await.unwrap();
    let yolo_file = dir(&app, &yolo_scope, "ses_compact_1").join(format!("{}.json", hash("perm_yolo_1")));
    let yolo_req = Snapshot {
        request_id: "perm_yolo_1".into(),
        session_id: "ses_compact_1".into(),
        resources: Vec::new(),
        action: None,
        request_message: None,
        source: None,
    };
    persist(
        &yolo_file,
        &Record {
            request: yolo_req.clone(),
            receipt: Some(Receipt {
                request: yolo_req,
                decision: "once".into(),
                origin: "yolo".into(),
                resolved_at: 42,
                reason: None,
            }),
        },
    )
    .unwrap();
    let yolo_asked = json!({
        "type": "permission.asked",
        "data": {
            "id": "perm_yolo_1",
            "sessionID": "ses_compact_1",
            "action": "edit",
            "resources": ["src/lib.rs"],
            "source": { "type": "tool", "messageID": "msg_yolo", "id": "call_yolo" }
        }
    });
    observe(&app, &endpoint, &yolo_asked, std::slice::from_ref(&ws), Some(&ws_str)).await.unwrap();
    let yolo_after = read(&yolo_file).unwrap().unwrap();
    assert!(yolo_after.request.action.is_none());
    assert!(yolo_after.request.source.is_none());

    server.abort();
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn confirm_notifies_peer_open_workspaces_and_still_persists_when_submitting_workspace_closes() {
    let base = dunce::canonicalize(crate::shared::test_dir("receipt-peer-confirm")).unwrap();
    let ws_dir = base.join("repo");
    let cfg_dir = base.join("cfg");
    std::fs::create_dir_all(&ws_dir).unwrap();
    std::fs::create_dir_all(&cfg_dir).unwrap();
    let (app, ws_a, server) = receipt_test_app(&base, &ws_dir, &cfg_dir).await;
    let ws_b = make_workspace(&ws_dir);
    app.inner.lock().unwrap().workspaces.push(ws_b.clone());
    let endpoint = app.native.endpoint().unwrap();
    let ws_str = ws_dir.to_string_lossy().into_owned();
    let sub = app.events.subscribe();

    // 1. Both open workspaces owning the directory receive permission.receiptsChanged on confirm.
    let req1 = json!({
        "id": "perm_peer_1",
        "sessionID": "ses_peer_1",
        "action": "edit",
        "resources": ["a.rs"],
        "source": { "type": "tool", "messageID": "msg_peer_1", "id": "call_1" }
    });
    let input1 = json!({ "decision": "reject", "message": "denied by A" });
    let prepared1 = prepare(&app, &endpoint, &req1, &input1, &ProofReadBudget::new()).await.unwrap();
    prepared1.confirm(&app, &endpoint, &ws_a, &ws_str).await.unwrap();
    let events1 = drain(&app, &sub);
    assert!(
        events1.iter().any(|e| {
            e["type"] == "permission.receiptsChanged"
                && e["instanceId"] == ws_a.id.to_string()
                && e["messageId"] == "msg_peer_1"
        }),
        "submitting workspace must be notified: {events1:?}"
    );
    assert!(
        events1.iter().any(|e| {
            e["type"] == "permission.receiptsChanged"
                && e["instanceId"] == ws_b.id.to_string()
                && e["messageId"] == "msg_peer_1"
        }),
        "peer open workspace must also be notified: {events1:?}"
    );

    // 2. If the submitting workspace closes before confirm, persistence still succeeds and peer is notified.
    let req2 = json!({
        "id": "perm_peer_2",
        "sessionID": "ses_peer_1",
        "action": "shell",
        "resources": ["echo ok"]
    });
    let input2 = json!({ "decision": "once" });
    let prepared2 = prepare(&app, &endpoint, &req2, &input2, &ProofReadBudget::new()).await.unwrap();
    let file2 = prepared2.file.clone();
    app.inner.lock().unwrap().workspaces.retain(|w| w.id != ws_a.id);
    prepared2.confirm(&app, &endpoint, &ws_a, &ws_str).await.unwrap();

    let stored2 = read(&file2).unwrap().unwrap();
    assert_eq!(stored2.receipt.as_ref().map(|r| r.origin.as_str()), Some("codenomad"));
    let events2 = drain(&app, &sub);
    assert!(!events2.iter().any(|e| e["instanceId"] == ws_a.id.to_string()), "closed workspace must not be notified");
    assert!(
        events2.iter().any(|e| e["type"] == "permission.receiptsChanged" && e["instanceId"] == ws_b.id.to_string()),
        "still-open peer workspace must be notified: {events2:?}"
    );

    server.abort();
    let _ = std::fs::remove_dir_all(&base);
}

async fn confirm_large_request(
    app: &Shared,
    ws: &Workspace,
    session: &str,
    id: &str,
    resources: Vec<String>,
) -> PathBuf {
    let endpoint = app.native.endpoint().unwrap();
    let request = json!({
        "id": id, "sessionID": session, "action": "edit",
        "resources": resources,
    });
    let prepared =
        prepare(app, &endpoint, &request, &json!({"decision":"once"}), &ProofReadBudget::new()).await.unwrap();
    let file = prepared.file.clone();
    prepared.confirm(app, &endpoint, ws, ws.path.to_str().unwrap()).await.unwrap();
    file
}

async fn unanchored_page(
    app: &Shared,
    ws: &Workspace,
    session: &str,
    cursor: Option<String>,
) -> (Status, usize, Value) {
    let response = list(
        State(app.clone()),
        Path((ws.id.to_string(), session.to_owned())),
        Ok(Query(Input { message_id: None, unanchored: Some("true".into()), cursor, limit: Some(16) })),
    )
    .await;
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 16 << 20).await.unwrap();
    (status, body.len(), serde_json::from_slice(&body).unwrap())
}

#[tokio::test]
async fn confirmed_multibyte_resources_remain_readable() {
    let base = crate::shared::test_dir("receipt-large-record");
    let (app, ws, server) = receipt_test_app(&base, &base, &base).await;
    for (count, unit) in [(42, "界"), (43, "界"), (64, "\0")] {
        let session = format!("ses_large_{count}");
        let file = confirm_large_request(&app, &ws, &session, "per_large", vec![unit.repeat(4096); count]).await;
        let (status, _, page) = unanchored_page(&app, &ws, &session, None).await;
        let bytes = fs::metadata(file).unwrap().len();
        assert_eq!(status, Status::OK, "{count} resources, {bytes} bytes on disk");
        assert_eq!(page["receipts"][0]["decision"], "once");
        assert_eq!(page["receipts"][0]["resources"].as_array().unwrap().len(), count);
        assert_eq!(page["receipts"][0]["resources"][count - 1], unit.repeat(4096));
    }
    server.abort();
    drop(app);
    let _ = fs::remove_dir_all(base);
}

#[tokio::test]
async fn large_receipt_pages_fit_the_client_and_advance_without_skipping() {
    let base = crate::shared::test_dir("receipt-large-page");
    let (app, ws, server) = receipt_test_app(&base, &base, &base).await;
    let session = "ses_large_page";
    let mut remaining = std::collections::HashSet::new();
    for i in 0..16 {
        let id = format!("per_page_{i:02}");
        let file = confirm_large_request(&app, &ws, session, &id, vec!["界".repeat(4096); 40]).await;
        assert!(read(&file).unwrap().unwrap().receipt.is_some());
        remaining.insert(id);
    }
    let mut cursor = None;
    let mut largest = 0;
    loop {
        let (status, bytes, page) = unanchored_page(&app, &ws, session, cursor.clone()).await;
        assert_eq!(status, Status::OK);
        let rows = page["receipts"].as_array().unwrap();
        largest = largest.max(bytes);
        for row in rows {
            assert!(remaining.remove(row["requestId"].as_str().unwrap()));
        }
        let Some(next) = page["next"].as_str() else { break };
        assert!(cursor.as_deref().is_none_or(|previous| next > previous));
        cursor = Some(next.to_owned());
    }
    server.abort();
    drop(app);
    let _ = fs::remove_dir_all(base);
    assert!(remaining.is_empty());
    assert!(largest <= 6 << 20, "largest receipt page: {largest} bytes, client limit: {}", 6 << 20);
}

#[tokio::test(flavor = "current_thread")]
async fn list_scans_receipt_files_off_async_worker_thread() {
    let base = dunce::canonicalize(crate::shared::test_dir("receipt-list-blocking")).unwrap();
    let ws_dir = base.join("repo");
    let cfg_dir = base.join("cfg");
    std::fs::create_dir_all(&ws_dir).unwrap();
    std::fs::create_dir_all(&cfg_dir).unwrap();
    let (app, ws, server) = receipt_test_app(&base, &ws_dir, &cfg_dir).await;
    let endpoint = app.native.endpoint().unwrap();
    let ws_str = ws_dir.to_string_lossy().into_owned();

    let req = json!({
        "id": "perm_list_1",
        "sessionID": "ses_list_1",
        "action": "edit",
        "resources": ["main.rs"],
        "source": { "type": "tool", "messageID": "msg_list_1", "id": "call_1" }
    });
    let input = json!({ "decision": "once" });
    let prepared = prepare(&app, &endpoint, &req, &input, &ProofReadBudget::new()).await.unwrap();
    prepared.confirm(&app, &endpoint, &ws, &ws_str).await.unwrap();

    *LAST_SCAN_THREAD.lock().unwrap() = None;
    let async_thread = std::thread::current().id();
    let response = list(
        State(app.clone()),
        Path((ws.id.to_string(), "ses_list_1".to_owned())),
        Ok(Query(Input { message_id: Some("msg_list_1".to_owned()), unanchored: None, cursor: None, limit: Some(10) })),
    )
    .await;
    assert_eq!(response.status(), Status::OK);
    let body = axum::body::to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["receipts"].as_array().map(Vec::len), Some(1));
    assert_eq!(json["receipts"][0]["requestId"], "perm_list_1");
    let scan_thread = *LAST_SCAN_THREAD.lock().unwrap();
    assert!(scan_thread.is_some(), "expected scan_receipts_page to run");
    assert_ne!(
        scan_thread,
        Some(async_thread),
        "receipts::list must offload directory/file scanning off the Tokio async worker thread"
    );

    server.abort();
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test(flavor = "current_thread")]
async fn capture_enriches_missing_message_and_resources_and_notifies_every_owning_workspace() {
    let base = dunce::canonicalize(crate::shared::test_dir("receipt-enrich-all-owners")).unwrap();
    let ws_dir = base.join("repo");
    let other_dir = base.join("other");
    let cfg_dir = base.join("cfg");
    std::fs::create_dir_all(&ws_dir).unwrap();
    std::fs::create_dir_all(&other_dir).unwrap();
    std::fs::create_dir_all(&cfg_dir).unwrap();
    let (app, ws_a, server) = receipt_test_app(&base, &ws_dir, &cfg_dir).await;
    let ws_b = make_workspace(&ws_dir);
    let ws_other = make_workspace(&other_dir);
    {
        let mut inner = app.inner.lock().unwrap();
        inner.workspaces.push(ws_b.clone());
        inner.workspaces.push(ws_other.clone());
    }
    let endpoint = app.native.endpoint().unwrap();
    let ws_str = ws_dir.to_string_lossy().into_owned();
    let sub = app.events.subscribe();

    // Compact denial already captured action and source, but missed message and resources.
    let partial_request = json!({
        "id": "perm_mr_1",
        "sessionID": "ses_mr_1",
        "action": "edit",
        "source": { "type": "tool", "messageID": "msg_mr_1", "id": "call_mr_1" }
    });
    let input = json!({ "decision": "reject", "message": "not now" });
    let prepared = prepare(&app, &endpoint, &partial_request, &input, &ProofReadBudget::new()).await.unwrap();
    let file = prepared.file.clone();
    prepared.confirm(&app, &endpoint, &ws_a, &ws_str).await.unwrap();
    let before = read(&file).unwrap().unwrap();
    let resolved_at = before.receipt.as_ref().unwrap().resolved_at;
    assert!(before.request.request_message.is_none());
    assert!(before.request.resources.is_empty());
    let _ = drain(&app, &sub);

    // A third owning workspace opens after confirm (not yet in observers).
    let ws_c = make_workspace(&ws_dir);
    app.inner.lock().unwrap().workspaces.push(ws_c.clone());

    // Late permission.asked arrives on ws_a only, supplying missing message and resources.
    let asked = json!({
        "type": "permission.asked",
        "location": { "directory": ws_str },
        "data": {
            "id": "perm_mr_1",
            "sessionID": "ses_mr_1",
            "action": "edit",
            "message": "Edit foo.rs",
            "resources": ["foo.rs"],
            "source": { "type": "tool", "messageID": "msg_mr_1", "id": "call_mr_1" }
        }
    });
    observe(&app, &endpoint, &asked, std::slice::from_ref(&ws_a), Some(&ws_str)).await.unwrap();

    let after = read(&file).unwrap().unwrap();
    let after_receipt = after.receipt.as_ref().unwrap();
    assert_eq!(after.request.request_message.as_deref(), Some("Edit foo.rs"));
    assert_eq!(after.request.resources, vec!["foo.rs".to_owned()]);
    assert_eq!(after_receipt.request.request_message.as_deref(), Some("Edit foo.rs"));
    assert_eq!(after_receipt.request.resources, vec!["foo.rs".to_owned()]);
    assert_eq!(after_receipt.origin, "codenomad");
    assert_eq!(after_receipt.decision, "reject");
    assert_eq!(after_receipt.reason.as_deref(), Some("not now"));
    assert_eq!(after_receipt.resolved_at, resolved_at);

    let events = drain(&app, &sub);
    for expected_ws in [&ws_a, &ws_b, &ws_c] {
        assert!(
            events.iter().any(|e| {
                e["type"] == "permission.receiptsChanged"
                    && e["instanceId"] == expected_ws.id.to_string()
                    && e["messageId"] == "msg_mr_1"
            }),
            "every owning workspace must be notified on enrichment ({}): {events:?}",
            expected_ws.id
        );
    }
    assert!(
        !events.iter().any(|e| e["instanceId"] == ws_other.id.to_string()),
        "unrelated workspace must not be notified: {events:?}"
    );

    server.abort();
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn is_record_file_matches_exact_64_lower_hex_json() {
    let valid = format!("{}.json", "a0".repeat(32));
    assert!(is_record_file(&valid));
    for bad in [
        format!("{}.json", "a".repeat(63)),
        format!("{}.json", "a".repeat(65)),
        format!("{}.json", "A".repeat(64)),
        format!("{}.json", "g".repeat(64)),
        "a".repeat(64),
        format!("{}/{}.json", "a".repeat(31), "b".repeat(32)),
        format!("{valid}\n"),
    ] {
        assert!(!is_record_file(&bad), "expected invalid record file: {bad:?}");
    }
}

#[test]
fn text_truncates_at_4096_utf16_units_including_split_surrogate() {
    assert_eq!(utf16_len("abc"), 3);
    assert_eq!(utf16_len("😀"), 2);

    let short = "ok 😀";
    assert_eq!(text(&json!(short)).as_deref(), Some(short));

    let multibyte_fits = "é".repeat(3000);
    assert!(multibyte_fits.len() > 4096);
    assert_eq!(text(&json!(multibyte_fits)), Some(multibyte_fits));

    let long_ascii = "x".repeat(5000);
    assert_eq!(text(&json!(long_ascii)), Some("x".repeat(4096)));

    let whole_pair = format!("{}😀tail", "a".repeat(4094));
    assert_eq!(text(&json!(whole_pair)), Some(format!("{}😀", "a".repeat(4094))));

    let split_pair = format!("{}😀tail", "a".repeat(4095));
    let expected = String::from_utf16_lossy(&split_pair.encode_utf16().take(4096).collect::<Vec<_>>());
    assert_eq!(text(&json!(split_pair)), Some(expected));
}
