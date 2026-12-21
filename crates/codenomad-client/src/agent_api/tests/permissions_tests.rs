use super::{TestServer, test_backend};
use crate::agent_api::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[test]
fn permissions_truncate_oversized_fields_at_utf8_boundaries_and_keep_siblings_usable() {
    // Place 3-byte ('漢') and 4-byte ('🚀') characters straddling the 4096-byte boundary.
    let long_action = format!("{}{}", "a".repeat(4094), "🚀tail");
    let long_resource = format!("{}{}", "b".repeat(4095), "漢tail");
    let long_message = format!("{}{}", "é".repeat(2047), "🚀extra");
    let many_resources: Vec<Value> = (0..80).map(|i| json!(format!("file_{i}.rs"))).collect();

    let payload = json!({
        "data": [
            42,
            {"id": "", "sessionID": "ses_1", "action": "bash", "resources": []},
            {"id": "../bad", "sessionID": "ses_1", "action": "bash", "resources": []},
            {"id": "perm_valid", "sessionID": "ses_1", "action": "bash", "resources": ["git status"], "message": "ok"},
            {"id": "perm_dup", "sessionID": "ses_1", "action": "read", "resources": ["a.txt"]},
            {"id": "perm_dup", "sessionID": "ses_1", "action": "bash", "resources": ["rm -rf /"]},
            {"id": "perm_action", "sessionID": "ses_1", "action": long_action, "resources": ["cmd"]},
            {"id": "perm_res_bytes", "sessionID": "ses_1", "action": "bash", "resources": [long_resource]},
            {"id": "perm_res_count", "sessionID": "ses_1", "action": "read", "resources": many_resources},
            {"id": "perm_msg", "sessionID": "ses_1", "action": "bash", "resources": ["ls"], "message": long_message},
            {"id": "perm_bad_fields", "sessionID": "ses_1", "action": 123, "resources": "not-array", "message": false},
            {"id": "perm_mixed_res", "sessionID": "ses_1", "action": "edit", "resources": ["a.rs", 99, "b.rs"]}
        ]
    });

    let parsed =
        permissions(&payload, "ses_1").expect("oversized or malformed entries must not fail list");
    let ids: Vec<&str> = parsed.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "perm_valid",
            "perm_dup",
            "perm_action",
            "perm_res_bytes",
            "perm_res_count",
            "perm_msg",
            "perm_bad_fields",
            "perm_mixed_res",
        ]
    );

    assert!(parsed[0].supported);
    assert_eq!(parsed[0].action, "bash");
    assert_eq!(parsed[0].resources, vec!["git status"]);
    assert_eq!(parsed[0].message, "ok");

    // Duplicate permission ID must demote the kept entry so approvals are refused while reject works.
    assert!(!parsed[1].supported);

    // 4094 'a' + '🚀' (4 bytes) -> must cut cleanly at 4094 bytes without splitting '🚀'.
    assert!(!parsed[2].supported);
    assert_eq!(parsed[2].action.len(), 4094);
    assert!(parsed[2].action.chars().all(|c| c == 'a'));

    // 4095 'b' + '漢' (3 bytes) -> must cut cleanly at 4095 bytes without splitting '漢'.
    assert!(!parsed[3].supported);
    assert_eq!(parsed[3].resources.len(), 1);
    assert_eq!(parsed[3].resources[0].len(), 4095);

    // > 64 resources -> capped at 64, marked unsupported for approval.
    assert!(!parsed[4].supported);
    assert_eq!(parsed[4].resources.len(), 64);
    assert_eq!(parsed[4].resources[0], "file_0.rs");
    assert_eq!(parsed[4].resources[63], "file_63.rs");

    // 2047 * 2 = 4094 bytes of 'é' + '🚀' (4 bytes) -> cut at 4094 bytes.
    assert!(!parsed[5].supported);
    assert_eq!(parsed[5].message.len(), 4094);
    assert!(parsed[5].message.chars().all(|c| c == 'é'));

    // Malformed action/resources/message fields on an owned id stay bounded so user can reject.
    assert!(!parsed[6].supported);
    assert!(parsed[6].action.is_empty());
    assert!(parsed[6].resources.is_empty());
    assert!(parsed[6].message.is_empty());

    // Non-string resource elements are skipped and mark permission unsupported for approval.
    assert!(!parsed[7].supported);
    assert_eq!(parsed[7].resources, vec!["a.rs", "b.rs"]);

    // Foreign, missing, null, or numeric sessionID must fail closed, even past index 128.
    for bad_session in [
        json!({"id":"p_other","sessionID":"other","action":"bash","resources":[]}),
        json!({"id":"p_missing","action":"bash","resources":[]}),
        json!({"id":"p_null","sessionID":null,"action":"bash","resources":[]}),
        json!({"id":"p_num","sessionID":123,"action":"bash","resources":[]}),
    ] {
        assert!(permissions(&json!({"data":[bad_session]}), "ses_1").is_err());
    }
    let mut over_128: Vec<Value> = (0..140)
        .map(|i| json!({"id": format!("p_{i}"), "sessionID": "ses_1", "action": "read", "resources": []}))
        .collect();
    over_128.push(
        json!({"id": "p_foreign_tail", "sessionID": "other", "action": "bash", "resources": []}),
    );
    assert!(permissions(&json!({"data": over_128}), "ses_1").is_err());

    // > 128 malformed entries before a valid entry must not hide the valid entry.
    let mut malformed_prefix: Vec<Value> = (0..135)
        .map(|_| json!({"id": "../bad", "sessionID": "ses_1", "action": "bash", "resources": []}))
        .collect();
    malformed_prefix.push(json!({"id": "p_after_malformed", "sessionID": "ses_1", "action": "read", "resources": ["ok.rs"]}));
    let recovered = permissions(&json!({"data": malformed_prefix}), "ses_1").unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].id, "p_after_malformed");
    assert!(recovered[0].supported);
}

#[test]
fn permission_metadata_keeps_the_exact_patch_and_prefers_file_path() {
    let patch = " @@ -1 +1 @@\r\n-old\r\n+🦀\r\n";
    let parse = |metadata| {
        permissions(
            &json!({"data": [{
                "id": "p_edit", "sessionID": "ses_1", "action": "edit",
                "resources": ["example.rs"], "metadata": metadata
            }]}),
            "ses_1",
        )
        .unwrap()
        .remove(0)
    };
    for (file_path, expected) in [(json!("a/b.rs"), "a/b.rs"), (json!(false), "b/c.rs")] {
        let request = parse(json!({"diff": patch, "filePath": file_path, "path": "b/c.rs"}));
        assert_eq!(
            request.diff,
            Some(PermissionDiff::Source {
                text: patch.into(),
                path: Some(expected.into())
            })
        );
        assert!(request.supported);
    }
    for diff in [json!({"patch": patch}), json!(" \t\r\n\u{feff}")] {
        let request = parse(json!({"diff": diff}));
        assert_eq!(request.diff, None);
        assert!(request.supported);
    }
}

#[test]
fn permission_queue_retains_small_patches_after_the_large_patch_budget() {
    let short = "変".repeat(PermissionDiff::PAGE_UNITS);
    let long_path = format!("{}/same.rs", "d".repeat(5000));
    let row = |id, patch, path| {
        json!({
            "id": id, "sessionID": "ses_limit", "action": "edit",
            "resources": ["same.rs"], "metadata": {"diff": patch, "filePath": path}
        })
    };
    let rows = json!({"data": [
        row("p_large", "x".repeat(32 * 1024 * 1024), ""),
        row("p_unavailable", "y".repeat(31_000), ""),
        row("p_short", short.clone(), long_path.as_str())
    ]});
    let requests = permissions(&rows, "ses_limit").unwrap();
    assert_eq!(requests[1].diff, Some(PermissionDiff::Deferred));
    assert!(requests[1].supported);
    assert!(requests[2].supported);
    assert_eq!(
        requests[2].diff,
        Some(PermissionDiff::Source {
            text: short.into(),
            path: Some(long_path.as_str().into()),
        }),
    );
    let p = PermissionDiffPath::from(long_path.as_str());
    assert_eq!(p.label, "same.rs");
    assert_ne!(p, PermissionDiffPath::from("other/same.rs"));
}

#[test]
fn approving_revalidates_the_patch_before_post_but_rejecting_does_not_require_a_match() {
    let posts = Arc::new(Mutex::new(Vec::new()));
    let captured = posts.clone();
    let row = json!({
        "id": "p_edit", "sessionID": "ses_1", "action": "edit",
        "resources": ["a.rs"], "metadata": {"diff": "-old\n+new\n", "path": "a.rs"}
    });
    let source = json!({"data": [row]}).to_string();
    let detail = json!({"data": row}).to_string();
    let server = TestServer::spawn(move |line, _| {
        if line.starts_with("POST ") {
            captured.lock().unwrap().push(line);
            r#"{"ok":true}"#.into()
        } else if line.contains("/permission/p_edit ") {
            detail.clone()
        } else {
            source.clone()
        }
    });
    let backend = test_backend(server.addr, "ses_1");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let reply = |decision: &str, review| {
        rt.block_on(backend.agent_action(&Action::Permission(
            "p_edit".into(),
            decision.into(),
            String::new(),
            review,
            None,
        )))
    };
    let current = rt
        .block_on(backend.permissions_snapshot())
        .unwrap()
        .rows
        .remove(0);
    let mut changed = current.review();
    changed.diff = Some(PermissionDiff::Source {
        text: "-old\n+other\n".into(),
        path: Some("a.rs".into()),
    });
    assert!(reply("once", None).is_err());
    assert!(reply("always", Some(changed.clone())).is_err());
    assert!(posts.lock().unwrap().is_empty());
    reply("reject", Some(changed)).unwrap();
    reply("once", Some(current.review())).unwrap();
    assert_eq!(posts.lock().unwrap().len(), 2);
}

#[test]
fn deferred_patches_load_by_request_and_denial_uses_the_compact_queue() {
    let paths = Arc::new(Mutex::new(Vec::new()));
    let captured = paths.clone();
    let patch = "-old\n+new\n".repeat(3_100);
    let summary = json!({"data": [
        {"id":"p_large","sessionID":"s","action":"edit","resources":["large.rs"],
         "metadata":{"codenomadPatchDeferred":true}},
        {"id":"p_next","sessionID":"s","action":"edit","resources":["next.rs"],
         "metadata":{"codenomadPatchDeferred":true}},
    ]})
    .to_string();
    let detail = json!({"data": {
        "id":"p_next","sessionID":"s","action":"edit","resources":["next.rs"],
        "metadata":{"diff":patch}
    }})
    .to_string();
    let server = TestServer::spawn(move |line, _| {
        captured.lock().unwrap().push(line.clone());
        if line.starts_with("POST ") {
            r#"{"ok":true}"#.into()
        } else if line.contains("/permission/p_next ") {
            detail.clone()
        } else {
            summary.clone()
        }
    });
    let backend = test_backend(server.addr, "s");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let rows = rt.block_on(backend.permissions_snapshot()).unwrap().rows;
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|row| row.diff == Some(PermissionDiff::Deferred))
    );
    rt.block_on(backend.agent_action(&Action::Permission(
        "p_large".into(),
        "reject".into(),
        String::new(),
        None,
        None,
    )))
    .unwrap();
    assert!(
        !paths
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.contains("/permission/p_large "))
    );
    let exact = rt.block_on(backend.permission_detail("p_next")).unwrap();
    assert_eq!(
        exact.diff,
        Some(PermissionDiff::Source {
            text: patch.into(),
            path: None
        })
    );
    rt.block_on(backend.agent_action(&Action::Permission(
        "p_next".into(),
        "once".into(),
        String::new(),
        Some(exact.review()),
        None,
    )))
    .unwrap();
}

#[test]
fn large_permission_response_above_16mib_streams_and_remains_rejectable() {
    let posts = Arc::new(Mutex::new(Vec::<String>::new()));
    let posts_srv = posts.clone();
    let big_diff = "d".repeat(18 * 1024 * 1024);
    let list_body = json!({
        "data": [
            {
                "id": "perm_huge_meta",
                "sessionID": "ses_big",
                "action": "edit",
                "resources": ["src/large.rs"],
                "source": {"type": "tool", "messageID": "msg_1", "id": "call_1"},
                "metadata": {"diff": big_diff, "partID": "prt_meta"}
            },
            {
                "id": "perm_sibling",
                "sessionID": "ses_big",
                "action": "bash",
                "resources": ["git status"]
            }
        ]
    })
    .to_string();
    assert!(list_body.len() > 16 * 1024 * 1024);
    let server = TestServer::spawn(move |line, _| {
        if line.starts_with("POST ") {
            posts_srv.lock().unwrap().push(line.clone());
            r#"{"ok":true}"#.into()
        } else {
            list_body.clone()
        }
    });
    let backend = test_backend(server.addr, "ses_big");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let snapshot = rt
        .block_on(backend.permissions_snapshot())
        .expect("> 16 MiB permission payload must stream without bricking the dock")
        .rows;
    assert_eq!(snapshot.len(), 2);
    assert_eq!(snapshot[0].id, "perm_huge_meta");
    assert!(snapshot[0].supported);
    assert_eq!(
        snapshot[0].tool,
        Some(ToolSource {
            message: "msg_1".into(),
            call: "prt_meta".into(),
        })
    );
    assert_eq!(snapshot[1].id, "perm_sibling");
    rt.block_on(backend.agent_action(&Action::Permission(
        "perm_huge_meta".into(),
        "reject".into(),
        "too large".into(),
        None,
        None,
    )))
    .expect("reject must succeed on > 16 MiB permission response");
    assert_eq!(posts.lock().unwrap().len(), 1);
}

#[test]
fn permission_stream_enforces_hard_cap_and_128_entry_limit() {
    // > 128 valid permissions keep the first 128, while still scanning past 128 for duplicates.
    let mut many: Vec<Value> = (0..135)
        .map(|i| {
            json!({
                "id": format!("perm_{i}"),
                "sessionID": "ses_cap",
                "action": "read",
                "resources": [format!("f_{i}.rs")]
            })
        })
        .collect();
    many.push(json!({
        "id": "perm_3",
        "sessionID": "ses_cap",
        "action": "bash",
        "resources": ["rm -rf /"]
    }));
    let parsed = permissions(&json!({"data": many}), "ses_cap").unwrap();
    assert_eq!(parsed.len(), 128);
    assert!(parsed[0].supported);
    assert!(
        !parsed[3].supported,
        "duplicate id past 128 must still demote kept permission"
    );

    // Hard stream cap rejects cleanly without hanging; mid-stream foreign sessionID fails closed.
    let oversized = json!({
        "data": [{
            "id": "perm_1",
            "sessionID": "ses_cap",
            "action": "edit",
            "resources": ["a.rs"],
            "metadata": {"diff": "x".repeat(4096)}
        }]
    })
    .to_string();
    let foreign_stream = json!({
        "data": [
            {
                "id": "perm_1",
                "sessionID": "ses_cap",
                "action": "edit",
                "resources": ["a.rs"],
                "metadata": {"diff": "x".repeat(2048)}
            },
            {
                "id": "perm_2",
                "sessionID": "ses_other",
                "action": "edit",
                "resources": ["b.rs"]
            }
        ]
    })
    .to_string();
    let server = TestServer::spawn(move |line, _| {
        if line.contains("/foreign") {
            foreign_stream.clone()
        } else {
            oversized.clone()
        }
    });
    let backend = test_backend(server.addr, "ses_cap");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let cap_err = rt.block_on(async {
        let resp = backend
            .client
            .get(format!("http://{}/cap", server.addr))
            .send()
            .await
            .unwrap();
        crate::agent_permissions::read_permissions_with_limits(resp, "ses_cap", 256, 1024).await
    });
    assert!(
        cap_err
            .err()
            .expect("stream cap should reject")
            .to_string()
            .contains("oversized")
    );

    let foreign_err = rt.block_on(async {
        let resp = backend
            .client
            .get(format!("http://{}/foreign", server.addr))
            .send()
            .await
            .unwrap();
        crate::agent_permissions::read_permissions_with_limits(resp, "ses_cap", 256, 65_536).await
    });
    assert!(
        foreign_err
            .err()
            .expect("foreign sessionID mid-stream should reject")
            .to_string()
            .contains("foreign permission")
    );
}

#[test]
fn bounded_permission_allows_reject_and_never_blocks_valid_sibling_replies() {
    let posts = Arc::new(Mutex::new(Vec::<String>::new()));
    let posts_srv = posts.clone();
    let oversized = format!("{}{}", "x".repeat(4095), "🚀");
    let valid_row = json!({"id": "perm_valid", "sessionID": "ses_p", "action": "bash", "resources": ["git status"]});
    let list_body = json!({
        "data": [
            valid_row,
            {"id": "perm_over", "sessionID": "ses_p", "action": "bash", "resources": [oversized]},
            {"id": "bad/../id", "sessionID": "ses_p", "action": "bash", "resources": []}
        ]
    })
    .to_string();
    let valid_detail = json!({"data": valid_row}).to_string();
    let server = TestServer::spawn(move |line, _| {
        if line.starts_with("POST ") {
            posts_srv.lock().unwrap().push(line.clone());
            r#"{"ok":true}"#.into()
        } else if line.contains("/permission/perm_valid ") {
            valid_detail.clone()
        } else {
            list_body.clone()
        }
    });
    let backend = test_backend(server.addr, "ses_p");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let rows = rt.block_on(backend.permissions_snapshot()).unwrap().rows;
    let valid_review = rows.iter().find(|p| p.id == "perm_valid").unwrap().review();
    let over_review = rows.iter().find(|p| p.id == "perm_over").unwrap().review();

    // Approving a bounded/truncated permission must fail without posting.
    assert!(
        rt.block_on(backend.agent_action(&Action::Permission(
            "perm_over".into(),
            "once".into(),
            String::new(),
            Some(over_review.clone()),
            None,
        )))
        .is_err()
    );
    assert!(
        rt.block_on(backend.agent_action(&Action::Permission(
            "perm_over".into(),
            "always".into(),
            String::new(),
            Some(over_review),
            None,
        )))
        .is_err()
    );
    assert!(posts.lock().unwrap().is_empty());

    // Rejecting the bounded permission must succeed.
    rt.block_on(backend.agent_action(&Action::Permission(
        "perm_over".into(),
        "reject".into(),
        "too large".into(),
        None,
        None,
    )))
    .expect("reject on bounded permission must succeed");

    // Approving a valid sibling in the same list must also succeed.
    rt.block_on(backend.agent_action(&Action::Permission(
        "perm_valid".into(),
        "once".into(),
        String::new(),
        Some(valid_review),
        None,
    )))
    .expect("valid sibling permission must remain actionable");

    let sent = posts.lock().unwrap().clone();
    assert_eq!(sent.len(), 2);
    assert!(sent[0].contains("/session/ses_p/permission/perm_over/reply"));
    assert!(sent[1].contains("/session/ses_p/permission/perm_valid/reply"));
}

#[test]
fn permissions_snapshot_for_distinguishes_queue_coverage_from_local_departure() {
    use std::io::Write;
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_srv = seen.clone();
    let handle = std::thread::spawn(move || {
        for incoming in listener.incoming() {
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = incoming else {
                break;
            };
            let Some(line) = super::read_http_request_line(&mut stream) else {
                continue;
            };
            seen_srv.lock().unwrap().push(line.clone());
            let (status, body) = if line.contains("/session/ses_other/permission") {
                (
                    "200 OK",
                    json!({
                        "data": [{
                            "id": "perm_ext",
                            "sessionID": "ses_other",
                            "action": "edit",
                            "resources": ["src/lib.rs"],
                            "metadata": {"codenomadPatchDeferred": true}
                        }]
                    })
                    .to_string(),
                )
            } else if line.contains("/session/ses_workspace/permission") {
                ("404 Not Found", r#"{"error":"Workspace not found"}"#.into())
            } else if line.contains("/session/ses_mismatch/permission") {
                (
                    "404 Not Found",
                    r#"{"_tag":"SessionNotFoundError","sessionID":"other"}"#.into(),
                )
            } else if line.contains("/session/ses_gone/permission") {
                (
                    "404 Not Found",
                    r#"{"_tag":"SessionNotFoundError","sessionID":"ses_gone"}"#.into(),
                )
            } else if line.contains("/session/ses_empty/permission") {
                ("200 OK", r#"{"data":[]}"#.into())
            } else if line.contains("/session/ses_deleted/permission") {
                ("404 Not Found", r#"{"error":"session not found"}"#.into())
            } else if line.contains("/session/ses_moved/permission") {
                (
                    "403 Forbidden",
                    r#"{"error":"Session does not belong to workspace","reason":"session_located_elsewhere"}"#.into(),
                )
            } else if line.contains("/session/ses_forbidden/permission") {
                ("403 Forbidden", r#"{"error":"Forbidden"}"#.into())
            } else {
                (
                    "500 Internal Server Error",
                    r#"{"error":"upstream failure"}"#.into(),
                )
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let backend = test_backend(addr, "ses_active");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    assert!(
        rt.block_on(backend.permissions_snapshot_for("../bad"))
            .is_none(),
        "invalid session id must not hit the server"
    );
    assert!(seen.lock().unwrap().is_empty());

    let perms = rt
        .block_on(backend.permissions_snapshot_for("ses_other"))
        .expect("target session snapshot should succeed");
    assert!(!perms.truncated);
    assert_eq!(perms.rows.len(), 1);
    assert_eq!(perms.rows[0].id, "perm_ext");
    assert_eq!(perms.rows[0].session_id, "ses_other");
    assert_eq!(perms.rows[0].diff, Some(PermissionDiff::Deferred));

    let gone = rt
        .block_on(backend.permissions_snapshot_for("ses_deleted"))
        .expect("HTTP 404 on deleted external session must confirm empty permissions");
    assert!(!gone.truncated && gone.rows.is_empty());

    let moved = rt
        .block_on(backend.permissions_snapshot_for("ses_moved"))
        .expect("HTTP 403 session_located_elsewhere must confirm empty permissions");
    assert!(!moved.truncated && moved.rows.is_empty());

    assert!(
        rt.block_on(backend.permissions_snapshot_for("ses_forbidden"))
            .is_none(),
        "generic/auth HTTP 403 without session_located_elsewhere must fail closed as None"
    );

    assert!(
        rt.block_on(backend.permissions_snapshot_for("ses_broken"))
            .is_none(),
        "HTTP 500 on external session read must fail closed as None"
    );

    for session in ["ses_workspace", "ses_mismatch"] {
        assert!(
            rt.block_on(backend.permission_owner_read(session))
                .is_none()
        );
    }
    for session in ["ses_empty", "ses_gone"] {
        let queue = rt
            .block_on(backend.permission_owner_read(session))
            .unwrap()
            .unwrap();
        assert!(!queue.truncated && queue.rows.is_empty());
    }
    assert!(matches!(
        rt.block_on(backend.permission_owner_read("ses_moved")),
        Some(Err(crate::catalog::SessionAbsence::LocatedElsewhere))
    ));
    let reqs = seen.lock().unwrap().clone();
    assert_eq!(reqs.len(), 10);
    assert!(reqs[0].contains("/session/ses_other/permission"));
    assert!(reqs[1].contains("/session/ses_deleted/permission"));
    assert!(reqs[2].contains("/session/ses_moved/permission"));
    assert!(reqs[3].contains("/session/ses_forbidden/permission"));
    assert!(reqs[4].contains("/session/ses_broken/permission"));

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}
